//! The private channel between `multizap mcp` and the running app.
//!
//! The app listens only where the person's own programs can reach it: a
//! socket that only they may open in MultiZap's runtime folder on Linux and
//! macOS (`mcp.sock`, mode 0600 in a 0700 folder), and a port on 127.0.0.1
//! on Windows. Each run writes a fresh secret, and on Windows its port, to
//! `mcp.key` in the same folder. The app opens every connection by proving
//! it knows that secret, and only then does the relay present the person's
//! access token, so a program that took over the port of a run that ended
//! never sees a token.
//!
//! The app runs the channel on threads of its own: one accepts, and each
//! connection has a reader and a writer. Requests queue for the interface
//! thread, which the waker wakes; replies go back through the connection's
//! writer, so a client that stops reading never holds up the interface.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::policy;
use super::protocol::{
    Admission, ClientHello, ClientInfo, IN_FLIGHT, OPENING_TIME, PROTOCOL, REPLY_LIMIT,
    REQUEST_LIMIT, Refusal, Reply, Request, ServerHello, client_name, line,
};

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(not(unix))]
type Stream = std::net::TcpStream;
#[cfg(unix)]
type Listener = std::os::unix::net::UnixListener;
#[cfg(not(unix))]
type Listener = std::net::TcpListener;

/// The socket's name in the runtime folder.
#[cfg(unix)]
pub const SOCKET_FILE: &str = "mcp.sock";
/// The run's secret, and on Windows its port, in the runtime folder.
pub const KEY_FILE: &str = "mcp.key";

/// The most clients connected at once.
pub const CONNECTIONS: usize = 4;

/// How long the app waits for a client to take a reply before letting the
/// connection go.
const WRITE_TIME: Duration = Duration::from_secs(10);

/// What `mcp.key` holds.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    proof: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
}

/// A tool call from a client, for the interface thread.
#[derive(Debug)]
pub struct Incoming {
    pub connection: u64,
    pub client: String,
    pub request: Request,
}

/// One connected client, as the settings page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Client {
    pub name: String,
    /// Unix seconds it connected.
    pub since: i64,
}

/// What the settings page shows of the channel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub clients: Vec<Client>,
    /// Unix seconds a connection was last turned away for its token.
    pub last_refused: Option<i64>,
}

struct Connection {
    client: Client,
    /// Another handle on the stream, to close it from here.
    stream: Stream,
    replies: mpsc::Sender<String>,
    gate: Arc<Gate>,
}

/// Holds a connection's reader while [`IN_FLIGHT`] of its requests await
/// answers.
#[derive(Default)]
struct Gate {
    waiting: Mutex<usize>,
    freed: Condvar,
    closed: AtomicBool,
}

impl Gate {
    /// Waits for room for one more request; `false` once the connection is
    /// closed.
    fn enter(&self) -> bool {
        let mut waiting = lock(&self.waiting);
        while *waiting >= IN_FLIGHT {
            if self.closed.load(Ordering::Relaxed) {
                return false;
            }
            waiting = self
                .freed
                .wait_timeout(waiting, Duration::from_secs(1))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        *waiting += 1;
        !self.closed.load(Ordering::Relaxed)
    }

    fn leave(&self) {
        let mut waiting = lock(&self.waiting);
        *waiting = waiting.saturating_sub(1);
        self.freed.notify_one();
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        self.freed.notify_all();
    }
}

impl Connection {
    fn close(&self) {
        self.gate.close();
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

struct Shared {
    verifier: Mutex<String>,
    enabled: AtomicBool,
    proof: String,
    stopping: AtomicBool,
    next: AtomicU64,
    connections: Mutex<HashMap<u64, Connection>>,
    incoming: Mutex<VecDeque<Incoming>>,
    last_refused: Mutex<Option<i64>>,
    wake: Box<dyn Fn() + Send + Sync>,
}

/// The app's end of the channel. Dropping it stops listening, closes every
/// connection and removes `mcp.key`.
pub struct Channel {
    shared: Arc<Shared>,
    dir: PathBuf,
    /// Where a connection to ourselves goes, to end the accepting thread.
    #[cfg(not(unix))]
    port: u16,
}

impl std::fmt::Debug for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Channel").field("dir", &self.dir).finish()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Channel {
    /// Starts listening in `dir`, admitting the token `verifier` was made
    /// from. `enabled` says whether any account shares its chats; `wake`
    /// wakes the interface thread when a request arrives or a client comes
    /// or goes.
    pub fn start(
        dir: &Path,
        verifier: String,
        enabled: bool,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        private_folder(dir)?;
        let (listener, port) = bind(dir)?;
        let shared = Arc::new(Shared {
            verifier: Mutex::new(verifier),
            enabled: AtomicBool::new(enabled),
            proof: policy::new_secret(),
            stopping: AtomicBool::new(false),
            next: AtomicU64::new(1),
            connections: Mutex::new(HashMap::new()),
            incoming: Mutex::new(VecDeque::new()),
            last_refused: Mutex::new(None),
            wake: Box::new(wake),
        });
        write_key(
            dir,
            &Key {
                proof: shared.proof.clone(),
                port,
            },
        )?;
        let accepting = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("mcp-accept".to_owned())
            .spawn(move || accept(listener, accepting))?;
        log::info!("assistant channel open");
        Ok(Self {
            shared,
            dir: dir.to_path_buf(),
            #[cfg(not(unix))]
            port: port.expect("a port on Windows"),
        })
    }

    /// Admits another token from now on and closes every connection made
    /// with the old one.
    pub fn set_verifier(&self, verifier: String) {
        *lock(&self.shared.verifier) = verifier;
        self.close_all();
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.shared.enabled.store(enabled, Ordering::Relaxed);
    }

    /// Closes every connection.
    pub fn close_all(&self) {
        for (_, connection) in lock(&self.shared.connections).drain() {
            connection.close();
        }
        lock(&self.shared.incoming).clear();
        (self.shared.wake)();
    }

    /// The requests that arrived since the last call, oldest first.
    pub fn take(&self) -> Vec<Incoming> {
        lock(&self.shared.incoming).drain(..).collect()
    }

    /// Answers a request. A connection that has gone takes nothing.
    pub fn reply(&self, connection: u64, reply: &Reply) {
        let connections = lock(&self.shared.connections);
        let Some(open) = connections.get(&connection) else {
            return;
        };
        let _ = open.replies.send(line(reply));
        open.gate.leave();
    }

    pub fn status(&self) -> Status {
        let mut clients: Vec<Client> = lock(&self.shared.connections)
            .values()
            .map(|connection| connection.client.clone())
            .collect();
        clients.sort_by(|a, b| (a.since, &a.name).cmp(&(b.since, &b.name)));
        Status {
            clients,
            last_refused: *lock(&self.shared.last_refused),
        }
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::Relaxed);
        // A connection to ourselves wakes the accepting thread, which sees
        // the flag and ends, letting go of the listener.
        #[cfg(unix)]
        let _ = Stream::connect(self.dir.join(SOCKET_FILE));
        #[cfg(not(unix))]
        let _ = Stream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], self.port)),
            Duration::from_secs(1),
        );
        for (_, connection) in lock(&self.shared.connections).drain() {
            connection.close();
        }
        let _ = std::fs::remove_file(self.dir.join(KEY_FILE));
        #[cfg(unix)]
        let _ = std::fs::remove_file(self.dir.join(SOCKET_FILE));
        log::info!("assistant channel closed");
    }
}

/// Makes `dir`, readable only by the person.
fn private_folder(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        builder.mode(0o700);
        builder.create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    builder.create(dir)
}

/// Listens on the socket, replacing one a run that ended left behind.
#[cfg(unix)]
fn bind(dir: &Path) -> std::io::Result<(Listener, Option<u16>)> {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(SOCKET_FILE);
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let listener = Listener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok((listener, None))
}

/// Listens on a port of 127.0.0.1 the system picks: only this computer
/// reaches it, never the network.
#[cfg(not(unix))]
fn bind(_dir: &Path) -> std::io::Result<(Listener, Option<u16>)> {
    let listener = Listener::bind(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))?;
    let port = listener.local_addr()?.port();
    Ok((listener, Some(port)))
}

/// Writes the key readable only by the person, whole: a client never reads
/// half of it.
fn write_key(dir: &Path, key: &Key) -> std::io::Result<()> {
    let partial = dir.join(format!("{KEY_FILE}.partial"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&partial)?.write_all(line(key).as_bytes())?;
    std::fs::rename(partial, dir.join(KEY_FILE))
}

fn accept(listener: Listener, shared: Arc<Shared>) {
    for stream in listener.incoming() {
        if shared.stopping.load(Ordering::Relaxed) {
            break;
        }
        let Ok(stream) = stream else {
            continue;
        };
        if lock(&shared.connections).len() >= CONNECTIONS {
            log::info!("assistant connection turned away: {CONNECTIONS} already connected");
            let _ = stream.shutdown(Shutdown::Both);
            continue;
        }
        let serving = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name("mcp-connection".to_owned())
            .spawn(move || serve(stream, &serving));
        if let Err(error) = spawned {
            log::warn!("could not serve an assistant connection: {error}");
        }
    }
}

/// Reads one line of at most `limit` bytes, without its newline. `None` at
/// the end of the stream, on a timeout, or past the limit.
fn read_line(reader: &mut impl BufRead, limit: usize) -> Option<String> {
    let mut bytes = Vec::new();
    let read = reader
        .take(limit as u64 + 1)
        .read_until(b'\n', &mut bytes)
        .ok()?;
    if read == 0 || bytes.last() != Some(&b'\n') {
        return None;
    }
    bytes.pop();
    String::from_utf8(bytes).ok()
}

fn serve(stream: Stream, shared: &Shared) {
    let Some(admitted) = admit(&stream, shared) else {
        let _ = stream.shutdown(Shutdown::Both);
        return;
    };
    let (id, client, mut reader) = admitted;
    log::info!("assistant connected: {client}");
    while let Some(text) = read_line(&mut reader, REQUEST_LIMIT) {
        let Ok(request) = serde_json::from_str::<Request>(&text) else {
            // Both ends come from one build, so this is no client of ours.
            log::info!("assistant connection sent something that is no request");
            break;
        };
        let Some(gate) = lock(&shared.connections)
            .get(&id)
            .map(|connection| Arc::clone(&connection.gate))
        else {
            break;
        };
        if !gate.enter() {
            break;
        }
        lock(&shared.incoming).push_back(Incoming {
            connection: id,
            client: client.clone(),
            request,
        });
        (shared.wake)();
    }
    if let Some(connection) = lock(&shared.connections).remove(&id) {
        connection.close();
    }
    log::info!("assistant disconnected: {client}");
    (shared.wake)();
}

/// The opening: the app proves itself, the client presents its token. On
/// success the connection is registered and its writer started.
fn admit(stream: &Stream, shared: &Shared) -> Option<(u64, String, BufReader<Stream>)> {
    let mut writer = stream.try_clone().ok()?;
    writer.set_write_timeout(Some(WRITE_TIME)).ok()?;
    writer
        .write_all(
            line(&ServerHello {
                protocol: PROTOCOL,
                proof: shared.proof.clone(),
            })
            .as_bytes(),
        )
        .ok()?;
    // The timeouts go on the reader's own handle: on Windows a cloned socket
    // keeps its own, and one left on it would end the connection as soon as
    // an answer took longer than the opening.
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    reader.get_ref().set_read_timeout(Some(OPENING_TIME)).ok()?;
    let hello: ClientHello = serde_json::from_str(&read_line(&mut reader, REQUEST_LIMIT)?).ok()?;
    let refusal = if hello.protocol != PROTOCOL {
        Some(Refusal::Protocol)
    } else if !policy::token_matches(&lock(&shared.verifier), &hello.token) {
        *lock(&shared.last_refused) = Some(crate::util::now());
        (shared.wake)();
        Some(Refusal::Token)
    } else if !shared.enabled.load(Ordering::Relaxed) {
        Some(Refusal::Disabled)
    } else {
        None
    };
    if let Some(reason) = refusal {
        log::info!("assistant connection refused: {reason:?}");
        let _ = writer.write_all(line(&Admission::Refused { reason }).as_bytes());
        return None;
    }
    reader.get_ref().set_read_timeout(None).ok()?;
    let name = client_name(&hello.client.name);
    let (replies, outgoing) = mpsc::channel::<String>();
    let id = shared.next.fetch_add(1, Ordering::Relaxed);
    let connection = Connection {
        client: Client {
            name: name.clone(),
            since: crate::util::now(),
        },
        stream: stream.try_clone().ok()?,
        replies,
        gate: Arc::default(),
    };
    {
        let mut connections = lock(&shared.connections);
        if connections.len() >= CONNECTIONS || shared.stopping.load(Ordering::Relaxed) {
            return None;
        }
        connections.insert(id, connection);
    }
    let welcome = line(&Admission::Welcome {
        protocol: PROTOCOL,
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
    });
    if writer.write_all(welcome.as_bytes()).is_err() {
        lock(&shared.connections).remove(&id);
        return None;
    }
    std::thread::Builder::new()
        .name("mcp-replies".to_owned())
        .spawn(move || {
            for reply in outgoing {
                if writer.write_all(reply.as_bytes()).is_err() {
                    let _ = writer.shutdown(Shutdown::Both);
                    break;
                }
            }
        })
        .ok()?;
    (shared.wake)();
    Some((id, name, reader))
}

/// Why the relay could not reach the app.
#[derive(Debug, PartialEq, Eq)]
pub enum Unreachable {
    /// MultiZap is not running, or has no access token.
    NotRunning,
    /// MultiZap turned the connection away.
    Refused(Refusal),
    /// MultiZap closed the connection without a word: it has as many
    /// clients as it takes.
    Closed,
}

/// The relay's end of a connection, once admitted.
pub struct Session {
    pub requests: Requests,
    pub replies: Replies,
    pub app_version: String,
}

/// Where the relay writes its requests.
pub struct Requests {
    writer: Stream,
}

/// Where the relay reads the app's replies.
pub struct Replies {
    reader: BufReader<Stream>,
}

impl Session {
    /// Connects to the app whose runtime folder is `dir`, checks it knows
    /// this run's secret, and presents `token`.
    pub fn connect(dir: &Path, token: &str, client: ClientInfo) -> Result<Self, Unreachable> {
        let key: Key = std::fs::read_to_string(dir.join(KEY_FILE))
            .ok()
            .and_then(|text| serde_json::from_str(text.trim_end()).ok())
            .ok_or(Unreachable::NotRunning)?;
        let stream = open(dir, &key).map_err(|_| Unreachable::NotRunning)?;
        // On the reader's own handle, as in `admit`.
        let mut reader = BufReader::new(stream.try_clone().map_err(|_| Unreachable::NotRunning)?);
        reader
            .get_ref()
            .set_read_timeout(Some(OPENING_TIME))
            .map_err(|_| Unreachable::NotRunning)?;
        let hello: ServerHello = read_line(&mut reader, REQUEST_LIMIT)
            .and_then(|text| serde_json::from_str(&text).ok())
            .ok_or(Unreachable::Closed)?;
        // Not the app that wrote the key: maybe a program that took over the
        // port of a run that ended. It gets nothing, least of all the token.
        if !policy::same(hello.proof.as_bytes(), key.proof.as_bytes()) {
            let _ = stream.shutdown(Shutdown::Both);
            return Err(Unreachable::NotRunning);
        }
        let mut writer = stream;
        writer
            .write_all(
                line(&ClientHello {
                    protocol: PROTOCOL,
                    token: token.to_owned(),
                    client,
                })
                .as_bytes(),
            )
            .map_err(|_| Unreachable::Closed)?;
        let admission: Admission = read_line(&mut reader, REQUEST_LIMIT)
            .and_then(|text| serde_json::from_str(&text).ok())
            .ok_or(Unreachable::Closed)?;
        match admission {
            Admission::Welcome { app_version, .. } => {
                // From here a reply may take as long as a search does; the
                // relay times each call out itself.
                reader
                    .get_ref()
                    .set_read_timeout(None)
                    .map_err(|_| Unreachable::Closed)?;
                Ok(Self {
                    requests: Requests { writer },
                    replies: Replies { reader },
                    app_version,
                })
            }
            Admission::Refused { reason } => Err(Unreachable::Refused(reason)),
        }
    }
}

impl Requests {
    pub fn send(&mut self, request: &Request) -> std::io::Result<()> {
        self.writer.write_all(line(request).as_bytes())
    }
}

impl Replies {
    /// The next reply, waiting for it. An error once the connection is
    /// closed, or on a line that is no reply.
    pub fn receive(&mut self) -> std::io::Result<Reply> {
        let mut bytes = Vec::new();
        let read = (&mut self.reader)
            .take(REPLY_LIMIT as u64 + 1)
            .read_until(b'\n', &mut bytes)?;
        if read == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        if bytes.pop() != Some(b'\n') {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        serde_json::from_slice(&bytes).map_err(|_| std::io::ErrorKind::InvalidData.into())
    }

    /// Gives up on a reply after `wait`, so a test cannot hang.
    #[cfg(test)]
    fn wait_at_most(&mut self, wait: Duration) {
        self.reader.get_ref().set_read_timeout(Some(wait)).unwrap();
    }
}

#[cfg(unix)]
fn open(dir: &Path, _key: &Key) -> std::io::Result<Stream> {
    Stream::connect(dir.join(SOCKET_FILE))
}

#[cfg(not(unix))]
fn open(_dir: &Path, key: &Key) -> std::io::Result<Stream> {
    let port = key
        .port
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
    Stream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        OPENING_TIME,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::protocol::{ANSWER_TIME, Call, Outcome};

    fn client() -> ClientInfo {
        ClientInfo {
            name: "Test client".into(),
            version: "1".into(),
        }
    }

    fn channel(dir: &Path, token: &str) -> Channel {
        Channel::start(dir, policy::verifier(token), true, || {}).unwrap()
    }

    /// Waits for the channel to queue `count` requests.
    fn requests(channel: &Channel, count: usize) -> Vec<Incoming> {
        let mut taken = Vec::new();
        for _ in 0..200 {
            taken.extend(channel.take());
            if taken.len() >= count {
                return taken;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{} of {count} requests arrived", taken.len());
    }

    #[test]
    fn a_client_with_the_token_is_answered_and_shown() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        assert_eq!(session.app_version, env!("CARGO_PKG_VERSION"));
        session
            .requests
            .send(&Request {
                id: 9,
                call: Call::ListAccounts,
            })
            .unwrap();
        let incoming = requests(&channel, 1);
        assert_eq!(incoming[0].client, "Test client");
        assert_eq!(incoming[0].request.call, Call::ListAccounts);
        let status = channel.status();
        assert_eq!(status.clients.len(), 1);
        assert_eq!(status.clients[0].name, "Test client");
        channel.reply(
            incoming[0].connection,
            &Reply {
                id: 9,
                outcome: Outcome::Ok(serde_json::json!({"accounts": []})),
            },
        );
        session.replies.wait_at_most(ANSWER_TIME);
        let reply = session.replies.receive().unwrap();
        assert_eq!(reply.id, 9);
    }

    /// Neither end gives up on a connection while an answer takes longer
    /// than the opening may: on Windows the opening's timeout once stayed on
    /// the readers' cloned sockets and ended both after two seconds.
    #[test]
    fn a_slow_answer_keeps_the_connection() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        let ask = |session: &mut Session, id| {
            session
                .requests
                .send(&Request {
                    id,
                    call: Call::ListAccounts,
                })
                .unwrap();
        };
        ask(&mut session, 1);
        let incoming = requests(&channel, 1);
        let answering = std::thread::spawn(move || {
            std::thread::sleep(OPENING_TIME + Duration::from_millis(500));
            channel.reply(
                incoming[0].connection,
                &Reply {
                    id: 1,
                    outcome: Outcome::Ok(serde_json::json!({"accounts": []})),
                },
            );
            channel
        });
        // The relay's reader waits as it does in use, with no timeout of
        // its own.
        let reply = session.replies.receive().unwrap();
        assert_eq!(reply.id, 1);
        let channel = answering.join().unwrap();
        ask(&mut session, 2);
        assert_eq!(requests(&channel, 1)[0].request.id, 2, "still connected");
    }

    #[test]
    fn a_wrong_token_is_refused_and_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let channel = channel(dir.path(), &policy::new_token());
        assert_eq!(
            Session::connect(dir.path(), &policy::new_token(), client()).err(),
            Some(Unreachable::Refused(Refusal::Token))
        );
        assert_eq!(
            Session::connect(dir.path(), "", client()).err(),
            Some(Unreachable::Refused(Refusal::Token))
        );
        let status = channel.status();
        assert!(status.clients.is_empty());
        assert!(status.last_refused.is_some());
        assert!(channel.take().is_empty());
    }

    #[test]
    fn nothing_is_admitted_while_no_account_shares_its_chats() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        channel.set_enabled(false);
        assert_eq!(
            Session::connect(dir.path(), &token, client()).err(),
            Some(Unreachable::Refused(Refusal::Disabled))
        );
        channel.set_enabled(true);
        assert!(Session::connect(dir.path(), &token, client()).is_ok());
    }

    #[test]
    fn another_token_closes_the_connections_made_with_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        let next = policy::new_token();
        channel.set_verifier(policy::verifier(&next));
        session.replies.wait_at_most(Duration::from_secs(5));
        assert!(session.replies.receive().is_err(), "closed");
        assert_eq!(
            Session::connect(dir.path(), &token, client()).err(),
            Some(Unreachable::Refused(Refusal::Token))
        );
        assert!(Session::connect(dir.path(), &next, client()).is_ok());
    }

    #[test]
    fn a_request_past_the_limit_ends_the_connection() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        let huge = format!(
            "{{\"id\":1,\"call\":{{\"write_draft\":{{\"chat\":\"c\",\"text\":\"{}\"}}}}}}\n",
            "x".repeat(REQUEST_LIMIT)
        );
        let _ = session.requests.writer.write_all(huge.as_bytes());
        session.replies.wait_at_most(Duration::from_secs(5));
        assert!(session.replies.receive().is_err());
        std::thread::sleep(Duration::from_millis(100));
        assert!(channel.take().is_empty());
        assert!(channel.status().clients.is_empty());
    }

    #[test]
    fn a_program_without_the_secret_never_gets_the_token() {
        let dir = tempfile::tempdir().unwrap();
        // A listener that is not the app: it does not know the run's secret.
        #[cfg(not(unix))]
        let (impostor, port) = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            (listener, Some(port))
        };
        #[cfg(unix)]
        let (impostor, port) = (Listener::bind(dir.path().join(SOCKET_FILE)).unwrap(), None);
        write_key(
            dir.path(),
            &Key {
                proof: policy::new_secret(),
                port,
            },
        )
        .unwrap();
        let heard = std::thread::spawn(move || {
            let (mut stream, _) = impostor.accept().unwrap();
            stream
                .write_all(
                    line(&ServerHello {
                        protocol: PROTOCOL,
                        proof: policy::new_secret(),
                    })
                    .as_bytes(),
                )
                .unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut heard = Vec::new();
            let _ = stream.read_to_end(&mut heard);
            heard
        });
        let token = policy::new_token();
        assert_eq!(
            Session::connect(dir.path(), &token, client()).err(),
            Some(Unreachable::NotRunning)
        );
        let heard = heard.join().unwrap();
        assert!(
            !String::from_utf8_lossy(&heard).contains(&token),
            "the token never leaves"
        );
        assert!(heard.is_empty());
    }

    #[test]
    fn no_more_clients_than_the_limit_connect() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let sessions: Vec<Session> = (0..CONNECTIONS)
            .map(|_| Session::connect(dir.path(), &token, client()).unwrap())
            .collect();
        assert_eq!(channel.status().clients.len(), CONNECTIONS);
        assert!(Session::connect(dir.path(), &token, client()).is_err());
        drop(sessions);
    }

    #[test]
    fn closing_the_channel_takes_the_key_away() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        assert!(dir.path().join(KEY_FILE).exists());
        drop(channel);
        assert!(!dir.path().join(KEY_FILE).exists());
        assert_eq!(
            Session::connect(dir.path(), &token, client()).err(),
            Some(Unreachable::NotRunning)
        );
    }

    #[cfg(unix)]
    #[test]
    fn only_the_person_may_open_the_socket_and_the_key() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("run");
        let _channel = channel(&dir, &policy::new_token());
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(SOCKET_FILE)), 0o600);
        assert_eq!(mode(&dir.join(KEY_FILE)), 0o600);
    }

    #[cfg(not(unix))]
    #[test]
    fn the_port_is_on_loopback_only() {
        let dir = tempfile::tempdir().unwrap();
        let channel = channel(dir.path(), &policy::new_token());
        let key: Key = serde_json::from_str(
            std::fs::read_to_string(dir.path().join(KEY_FILE))
                .unwrap()
                .trim_end(),
        )
        .unwrap();
        assert_eq!(key.port, Some(channel.port));
        // Only 127.0.0.1 answers; the machine's other addresses do not.
        let others: Vec<std::net::IpAddr> = std::net::UdpSocket::bind("0.0.0.0:0")
            .and_then(|socket| {
                socket.connect("192.0.2.1:9")?;
                socket.local_addr()
            })
            .map(|address| vec![address.ip()])
            .unwrap_or_default();
        for address in others.into_iter().filter(|ip| !ip.is_loopback()) {
            assert!(
                std::net::TcpStream::connect_timeout(
                    &std::net::SocketAddr::new(address, channel.port),
                    Duration::from_millis(500)
                )
                .is_err(),
                "{address} must not reach the channel"
            );
        }
    }
}
