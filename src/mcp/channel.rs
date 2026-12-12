//! The private channel between `multizap mcp` and the running app.
//!
//! The app listens only where the person's own programs can reach it: a
//! socket that only they may open in MultiZap's runtime folder on Linux and
//! macOS (`mcp.sock`, mode 0600 in a 0700 folder), and a port on 127.0.0.1
//! on Windows. Each run writes a fresh secret, and on Windows its port, to
//! `mcp.key` in the same folder. The relay opens every connection with a
//! random challenge, the app answers it with an HMAC under that secret, and
//! only then does the relay present the person's access token: a program
//! that took over the port of a run that ended never sees a token, and an
//! answer it heard on another connection does not pass for a new one. The
//! secret itself never goes on the channel.
//!
//! The app runs the channel on threads of its own: one accepts, and each
//! connection has a reader and a writer. A connection takes one of
//! [`CONNECTIONS`] places as it is accepted, before its thread starts, and
//! its whole opening runs by one deadline. Requests queue for the interface
//! thread, which the waker wakes; replies go back through the connection's
//! writer, so a client that stops reading never holds up the interface. A
//! request holds one of its connection's [`IN_FLIGHT`] places until its reply
//! is written to the connection, which bounds what waits on either side.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use super::policy;
use super::protocol::{
    Admission, Challenge, ClientHello, ClientInfo, ErrorCode, IN_FLIGHT, OPENING_LIMIT,
    OPENING_TIME, Outcome, PROTOCOL, REPLY_LIMIT, REQUEST_LIMIT, Refusal, Reply, Request,
    ServerHello, ToolError, client_name, line,
};
use crate::settings::{hex, unhex};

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

/// The most clients connected or opening at once.
pub const CONNECTIONS: usize = 4;

/// How long the app waits for a client to take a reply before letting the
/// connection go.
const WRITE_TIME: Duration = Duration::from_secs(10);

/// Bytes of the run's secret and of a challenge's nonce.
const SECRET_BYTES: usize = 32;

/// Goes before the nonce in every proof, so an HMAC under the run's secret
/// made for anything else never passes for one.
const PROOF_LABEL: &[u8] = b"multizap mcp channel proof v1\0";

/// What `mcp.key` holds.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    /// The run's secret, in hex.
    secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
}

/// The answer to `nonce` that only an app holding `secret` can give.
fn proof(secret: &[u8], nonce: &[u8]) -> String {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(secret).expect("HMAC takes any key");
    mac.update(PROOF_LABEL);
    mac.update(nonce);
    hex(&mac.finalize().into_bytes())
}

/// A secret or a nonce read back from hex: exactly [`SECRET_BYTES`] bytes.
/// Anything else, which may come from a peer not trusted yet, is refused
/// before it is decoded.
fn secret_bytes(text: &str) -> Option<Vec<u8>> {
    (text.len() == SECRET_BYTES * 2 && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| unhex(text))
        .flatten()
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
    /// Replies for the connection's writer. No more than [`IN_FLIGHT`] ever
    /// wait here, since each holds a place in `gate` until it is written.
    replies: mpsc::SyncSender<String>,
    gate: Arc<Gate>,
}

/// Holds a connection's reader while [`IN_FLIGHT`] of its requests have
/// replies not yet written.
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

/// Everything that decides who is admitted, under one lock: the token is
/// checked and a connection registered in the same hold of it that a new
/// token takes to close the old one's connections.
struct State {
    verifier: String,
    connections: HashMap<u64, Connection>,
    /// Openings in progress, each holding a place among [`CONNECTIONS`].
    opening: usize,
    /// Requests of open connections only: a connection that closes takes its
    /// own out.
    incoming: VecDeque<Incoming>,
    last_refused: Option<i64>,
}

impl State {
    fn close_every(&mut self) {
        for (_, connection) in self.connections.drain() {
            connection.close();
        }
        self.incoming.clear();
    }
}

struct Shared {
    state: Mutex<State>,
    enabled: AtomicBool,
    /// The run's secret, as `mcp.key` holds it in hex.
    secret: Vec<u8>,
    stopping: AtomicBool,
    next: AtomicU64,
    wake: Box<dyn Fn() + Send + Sync>,
}

/// A place among [`CONNECTIONS`], taken as a connection is accepted and given
/// back when its opening ends, however it ends, unless it was admitted.
struct Place {
    shared: Option<Arc<Shared>>,
}

impl Place {
    /// A place, if one is free.
    fn take(shared: &Arc<Shared>) -> Option<Self> {
        let mut state = lock(&shared.state);
        if state.connections.len() + state.opening >= CONNECTIONS {
            return None;
        }
        state.opening += 1;
        Some(Self {
            shared: Some(Arc::clone(shared)),
        })
    }

    /// Hands the place to the connection being registered in `state`.
    fn admitted(mut self, state: &mut State) {
        state.opening -= 1;
        self.shared = None;
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.take() {
            lock(&shared.state).opening -= 1;
        }
    }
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
        let secret = policy::new_secret();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                verifier,
                connections: HashMap::new(),
                opening: 0,
                incoming: VecDeque::new(),
                last_refused: None,
            }),
            enabled: AtomicBool::new(enabled),
            secret: secret_bytes(&secret).expect("a fresh secret"),
            stopping: AtomicBool::new(false),
            next: AtomicU64::new(1),
            wake: Box::new(wake),
        });
        write_key(dir, &Key { secret, port })?;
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
    /// with the old one, along with the requests they left: an opening that
    /// presented the old token is either among those closed or refused.
    pub fn set_verifier(&self, verifier: String) {
        {
            let mut state = lock(&self.shared.state);
            state.verifier = verifier;
            state.close_every();
        }
        (self.shared.wake)();
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.shared.enabled.store(enabled, Ordering::Relaxed);
    }

    /// Closes every connection.
    pub fn close_all(&self) {
        lock(&self.shared.state).close_every();
        (self.shared.wake)();
    }

    /// The requests that arrived since the last call, oldest first.
    pub fn take(&self) -> Vec<Incoming> {
        self.take_at_most(usize::MAX)
    }

    /// At most `most` of the requests that arrived, oldest first. While more
    /// wait, it wakes the interface thread again, so a later frame takes
    /// them.
    pub fn take_at_most(&self, most: usize) -> Vec<Incoming> {
        let (taken, more) = {
            let mut state = lock(&self.shared.state);
            let count = most.min(state.incoming.len());
            let taken: Vec<Incoming> = state.incoming.drain(..count).collect();
            (taken, !state.incoming.is_empty())
        };
        if more {
            (self.shared.wake)();
        }
        taken
    }

    /// Answers a request. A connection that has gone takes nothing. A reply
    /// longer than the relay reads goes as an error instead, so the
    /// connection outlives it.
    pub fn reply(&self, connection: u64, reply: &Reply) {
        let mut text = line(reply);
        if text.len() > REPLY_LIMIT + 1 {
            log::warn!(
                "assistant reply of {} bytes is past the channel's limit",
                text.len()
            );
            text = line(&Reply {
                id: reply.id,
                outcome: Outcome::Error(ToolError::new(
                    ErrorCode::Internal,
                    "MultiZap's answer was too long to send. Ask for fewer messages or hits.",
                )),
            });
        }
        let state = lock(&self.shared.state);
        if let Some(open) = state.connections.get(&connection) {
            // Each request holds its place until its reply is written, so
            // only a second reply to one request could find this full.
            let _ = open.replies.try_send(text);
        }
    }

    pub fn status(&self) -> Status {
        let state = lock(&self.shared.state);
        let mut clients: Vec<Client> = state
            .connections
            .values()
            .map(|connection| connection.client.clone())
            .collect();
        clients.sort_by(|a, b| (a.since, &a.name).cmp(&(b.since, &b.name)));
        Status {
            clients,
            last_refused: state.last_refused,
        }
    }

    /// How many requests wait for [`Channel::take`].
    #[cfg(test)]
    pub(crate) fn queued(&self) -> usize {
        lock(&self.shared.state).incoming.len()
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
        lock(&self.shared.state).close_every();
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
        // The place is taken before the thread exists: openings count, so
        // programs that never finish one cannot pile up threads.
        let Some(place) = Place::take(&shared) else {
            log::info!(
                "assistant connection turned away: {CONNECTIONS} already connected or opening"
            );
            let _ = stream.shutdown(Shutdown::Both);
            continue;
        };
        let deadline = Instant::now() + OPENING_TIME;
        let serving = Arc::clone(&shared);
        // A thread that cannot start drops its closure, place and all, which
        // gives the place back.
        let spawned = std::thread::Builder::new()
            .name("mcp-connection".to_owned())
            .spawn(move || serve(stream, &serving, place, deadline));
        if let Err(error) = spawned {
            log::warn!("could not serve an assistant connection: {error}");
        }
    }
}

/// A connection's reading end. While it has a deadline, each read waits only
/// for what is left of it, so a peer that trickles bytes cannot stretch the
/// opening past it.
struct Timed {
    stream: Stream,
    deadline: Option<Instant>,
}

impl Timed {
    fn opening(stream: Stream, deadline: Instant) -> Self {
        Self {
            stream,
            deadline: Some(deadline),
        }
    }

    /// Lifts the deadline: from here an answer may take as long as a search
    /// does.
    fn settle(&mut self) -> std::io::Result<()> {
        self.deadline = None;
        self.stream.set_read_timeout(None)
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(deadline) = self.deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
        }
        self.stream.read(buf)
    }
}

/// Writes `text` whole by `deadline`.
fn write_by(stream: &mut Stream, text: &str, deadline: Instant) -> std::io::Result<()> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(std::io::ErrorKind::TimedOut.into());
    }
    stream.set_write_timeout(Some(left))?;
    stream.write_all(text.as_bytes())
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

fn serve(stream: Stream, shared: &Shared, place: Place, deadline: Instant) {
    let Some((id, client, gate, mut reader)) = admit(&stream, shared, place, deadline) else {
        let _ = stream.shutdown(Shutdown::Both);
        return;
    };
    // The client names itself, so its name stays out of the log, which goes
    // with bug reports.
    log::info!("assistant connected");
    while let Some(text) = read_line(&mut reader, REQUEST_LIMIT) {
        let Ok(request) = serde_json::from_str::<Request>(&text) else {
            // Both ends come from one build, so this is no client of ours.
            log::info!("assistant connection sent something that is no request");
            break;
        };
        if !gate.enter() {
            break;
        }
        let mut state = lock(&shared.state);
        // Closed meanwhile, by a new token perhaps: its requests go nowhere.
        if !state.connections.contains_key(&id) {
            break;
        }
        state.incoming.push_back(Incoming {
            connection: id,
            client: client.clone(),
            request,
        });
        drop(state);
        (shared.wake)();
    }
    forget(shared, id);
    log::info!("assistant disconnected");
    (shared.wake)();
}

/// Lets connection `id` go: closes it and drops the requests it left.
fn forget(shared: &Shared, id: u64) {
    let mut state = lock(&shared.state);
    if let Some(connection) = state.connections.remove(&id) {
        connection.close();
    }
    state.incoming.retain(|incoming| incoming.connection != id);
}

/// What the opening came to.
enum Verdict {
    Admitted,
    Refused(Refusal),
    /// The channel is closing.
    Stopping,
}

/// The opening, all by `deadline`: the relay's challenge, the app's proof,
/// the relay's token. On success the connection is registered and its
/// writer started, and `place` becomes its place among [`CONNECTIONS`];
/// otherwise the place is given back.
fn admit(
    stream: &Stream,
    shared: &Shared,
    place: Place,
    deadline: Instant,
) -> Option<(u64, String, Arc<Gate>, BufReader<Timed>)> {
    let mut writer = stream.try_clone().ok()?;
    // The timeouts go on the reader's own handle: on Windows a cloned socket
    // keeps its own, and one left on it would end the connection as soon as
    // an answer took longer than the opening.
    let mut reader = BufReader::new(Timed::opening(stream.try_clone().ok()?, deadline));
    let challenge: Challenge =
        serde_json::from_str(&read_line(&mut reader, OPENING_LIMIT)?).ok()?;
    let nonce = secret_bytes(&challenge.nonce)?;
    let answer = ServerHello {
        protocol: PROTOCOL,
        proof: proof(&shared.secret, &nonce),
    };
    write_by(&mut writer, &line(&answer), deadline).ok()?;
    let hello: ClientHello = serde_json::from_str(&read_line(&mut reader, OPENING_LIMIT)?).ok()?;
    let name = client_name(&hello.client.name);
    let (replies, outgoing) = mpsc::sync_channel::<String>(IN_FLIGHT);
    let gate = Arc::<Gate>::default();
    let id = shared.next.fetch_add(1, Ordering::Relaxed);
    let connection = Connection {
        client: Client {
            name: name.clone(),
            since: crate::util::now(),
        },
        stream: stream.try_clone().ok()?,
        replies,
        gate: Arc::clone(&gate),
    };
    let verdict = {
        let mut state = lock(&shared.state);
        let verdict = if shared.stopping.load(Ordering::Relaxed) {
            Verdict::Stopping
        } else if hello.protocol != PROTOCOL {
            Verdict::Refused(Refusal::Protocol)
        } else if !policy::token_matches(&state.verifier, &hello.token) {
            state.last_refused = Some(crate::util::now());
            Verdict::Refused(Refusal::Token)
        } else if !shared.enabled.load(Ordering::Relaxed) {
            Verdict::Refused(Refusal::Disabled)
        } else {
            Verdict::Admitted
        };
        if let Verdict::Admitted = verdict {
            place.admitted(&mut state);
            state.connections.insert(id, connection);
        }
        verdict
    };
    match verdict {
        Verdict::Admitted => {}
        Verdict::Stopping => return None,
        Verdict::Refused(reason) => {
            if reason == Refusal::Token {
                (shared.wake)();
            }
            log::info!("assistant connection refused: {reason:?}");
            let _ = write_by(&mut writer, &line(&Admission::Refused { reason }), deadline);
            return None;
        }
    }
    let welcome = line(&Admission::Welcome {
        protocol: PROTOCOL,
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
    });
    let started = write_by(&mut writer, &welcome, deadline).is_ok()
        && reader.get_mut().settle().is_ok()
        && writer.set_write_timeout(Some(WRITE_TIME)).is_ok()
        && write_replies(writer, outgoing, Arc::clone(&gate)).is_ok();
    if !started {
        forget(shared, id);
        return None;
    }
    (shared.wake)();
    Some((id, name, gate, reader))
}

/// Writes a connection's replies as the interface thread queues them, and
/// gives each request's place back once its reply is on the connection. A
/// reply it cannot write closes the connection, its reader included.
fn write_replies(
    mut writer: Stream,
    outgoing: mpsc::Receiver<String>,
    gate: Arc<Gate>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("mcp-replies".to_owned())
        .spawn(move || {
            for reply in outgoing {
                if writer.write_all(reply.as_bytes()).is_err() {
                    gate.close();
                    let _ = writer.shutdown(Shutdown::Both);
                    break;
                }
                gate.leave();
            }
        })
        .map(drop)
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
    /// A write failed partway, and the connection was closed for it.
    closed: bool,
}

/// Where the relay reads the app's replies.
pub struct Replies {
    reader: BufReader<Timed>,
}

impl Session {
    /// Connects to the app whose runtime folder is `dir`, has it prove it
    /// holds this run's secret, and presents `token`.
    pub fn connect(dir: &Path, token: &str, client: ClientInfo) -> Result<Self, Unreachable> {
        let key: Key = std::fs::read_to_string(dir.join(KEY_FILE))
            .ok()
            .and_then(|text| serde_json::from_str(text.trim_end()).ok())
            .ok_or(Unreachable::NotRunning)?;
        let secret = secret_bytes(&key.secret).ok_or(Unreachable::NotRunning)?;
        let mut writer = open(dir, &key).map_err(|_| Unreachable::NotRunning)?;
        let deadline = Instant::now() + OPENING_TIME;
        // On the reader's own handle, as in `admit`.
        let mut reader = BufReader::new(Timed::opening(
            writer.try_clone().map_err(|_| Unreachable::NotRunning)?,
            deadline,
        ));
        let nonce = policy::new_secret();
        let expected = proof(&secret, &secret_bytes(&nonce).expect("a fresh nonce"));
        write_by(
            &mut writer,
            &line(&Challenge {
                protocol: PROTOCOL,
                nonce,
            }),
            deadline,
        )
        .map_err(|_| Unreachable::Closed)?;
        let hello: ServerHello = read_line(&mut reader, OPENING_LIMIT)
            .and_then(|text| serde_json::from_str(&text).ok())
            .ok_or(Unreachable::Closed)?;
        // Not the app that wrote the key: maybe a program that took over the
        // port of a run that ended, replaying what it heard before. It gets
        // nothing, least of all the token.
        if !policy::same(hello.proof.as_bytes(), expected.as_bytes()) {
            let _ = writer.shutdown(Shutdown::Both);
            return Err(Unreachable::NotRunning);
        }
        if hello.protocol != PROTOCOL {
            let _ = writer.shutdown(Shutdown::Both);
            return Err(Unreachable::Refused(Refusal::Protocol));
        }
        let presented = line(&ClientHello {
            protocol: PROTOCOL,
            token: token.to_owned(),
            client,
        });
        // Only a token MultiZap never made is that long.
        if presented.len() > OPENING_LIMIT + 1 {
            let _ = writer.shutdown(Shutdown::Both);
            return Err(Unreachable::Refused(Refusal::Token));
        }
        write_by(&mut writer, &presented, deadline).map_err(|_| Unreachable::Closed)?;
        let admission: Admission = read_line(&mut reader, OPENING_LIMIT)
            .and_then(|text| serde_json::from_str(&text).ok())
            .ok_or(Unreachable::Closed)?;
        match admission {
            Admission::Welcome { app_version, .. } => {
                // From here a reply may take as long as a search does; the
                // relay times each call out itself.
                reader.get_mut().settle().map_err(|_| Unreachable::Closed)?;
                Ok(Self {
                    requests: Requests {
                        writer,
                        closed: false,
                    },
                    replies: Replies { reader },
                    app_version,
                })
            }
            Admission::Refused { reason } => Err(Unreachable::Refused(reason)),
        }
    }
}

impl Requests {
    /// Writes `request` by `deadline`. A request longer than the app reads
    /// ([`REQUEST_LIMIT`]) fails with `InvalidInput`, and a deadline already
    /// past with `TimedOut`, both before anything is written, so the
    /// connection stays usable. A write that fails or runs out of time
    /// partway closes the connection, whose next line could only be torn.
    pub fn send(&mut self, request: &Request, deadline: Instant) -> std::io::Result<()> {
        let text = line(request);
        if text.len() > REQUEST_LIMIT + 1 {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        if deadline <= Instant::now() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        let written = write_by(&mut self.writer, &text, deadline);
        if written.is_err() {
            let _ = self.writer.shutdown(Shutdown::Both);
            self.closed = true;
        }
        written
    }

    /// Whether a failed write closed the connection.
    pub fn closed(&self) -> bool {
        self.closed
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
        self.reader
            .get_ref()
            .stream
            .set_read_timeout(Some(wait))
            .unwrap();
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
    use crate::mcp::protocol::{ANSWER_TIME, Call, DRAFT_MAX, WriteDraftArgs};
    use std::sync::Barrier;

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

    /// Waits until `done`, for a few seconds at most.
    fn eventually(mut done: impl FnMut() -> bool) -> bool {
        for _ in 0..500 {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn ask(session: &mut Session, id: u64) {
        session
            .requests
            .send(
                &Request {
                    id,
                    call: Call::ListAccounts,
                },
                Instant::now() + ANSWER_TIME,
            )
            .unwrap();
    }

    fn answer(channel: &Channel, incoming: &Incoming, outcome: Outcome) {
        channel.reply(
            incoming.connection,
            &Reply {
                id: incoming.request.id,
                outcome,
            },
        );
    }

    fn no_accounts() -> Outcome {
        Outcome::Ok(serde_json::json!({"accounts": []}))
    }

    fn draft(chat: String, text: String) -> Request {
        Request {
            id: u64::MAX,
            call: Call::WriteDraft(WriteDraftArgs {
                account: Some("12".into()),
                chat,
                text,
                replace: true,
            }),
        }
    }

    fn key_in(dir: &Path) -> Key {
        serde_json::from_str(
            std::fs::read_to_string(dir.join(KEY_FILE))
                .unwrap()
                .trim_end(),
        )
        .unwrap()
    }

    /// A bare connection to the channel, as any local program may open one.
    fn raw(dir: &Path) -> Stream {
        open(dir, &key_in(dir)).unwrap()
    }

    /// A listener that is not the app, where `mcp.key` in `dir` may point.
    fn impostor_at(dir: &Path) -> (Listener, Option<u16>) {
        #[cfg(unix)]
        {
            (Listener::bind(dir.join(SOCKET_FILE)).unwrap(), None)
        }
        #[cfg(not(unix))]
        {
            let _ = dir;
            let listener = Listener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            (listener, Some(port))
        }
    }

    /// Whether the other end closed `stream` within `wait`, rather than
    /// saying something or keeping quiet.
    fn ended(stream: &mut Stream, wait: Duration) -> bool {
        stream.set_read_timeout(Some(wait)).unwrap();
        let mut byte = [0u8; 1];
        match stream.read(&mut byte) {
            Ok(read) => read == 0,
            Err(error) => !matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
        }
    }

    /// Whether the app closed `session`'s connection, rather than leaving it
    /// open and quiet.
    fn closed(session: &mut Session) -> bool {
        session.replies.wait_at_most(Duration::from_secs(5));
        match session.replies.receive() {
            Ok(_) => false,
            Err(error) => !matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
        }
    }

    /// What the app answers a challenge with `nonce` on a connection of
    /// its own, if anything.
    fn answer_to(dir: &Path, nonce: &str) -> Option<String> {
        let mut stream = raw(dir);
        stream
            .write_all(
                line(&Challenge {
                    protocol: PROTOCOL,
                    nonce: nonce.to_owned(),
                })
                .as_bytes(),
            )
            .unwrap();
        stream.set_read_timeout(Some(OPENING_TIME * 2)).unwrap();
        read_line(&mut BufReader::new(stream), OPENING_LIMIT)
    }

    #[test]
    fn a_client_with_the_token_is_answered_and_shown() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        assert_eq!(session.app_version, env!("CARGO_PKG_VERSION"));
        ask(&mut session, 9);
        let incoming = requests(&channel, 1);
        assert_eq!(incoming[0].client, "Test client");
        assert_eq!(incoming[0].request.call, Call::ListAccounts);
        let status = channel.status();
        assert_eq!(status.clients.len(), 1);
        assert_eq!(status.clients[0].name, "Test client");
        answer(&channel, &incoming[0], no_accounts());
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
        ask(&mut session, 1);
        let incoming = requests(&channel, 1);
        let answering = std::thread::spawn(move || {
            std::thread::sleep(OPENING_TIME + Duration::from_millis(500));
            answer(&channel, &incoming[0], no_accounts());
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
        // A token far longer than any MultiZap makes never leaves.
        assert_eq!(
            Session::connect(dir.path(), &"x".repeat(OPENING_LIMIT), client()).err(),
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
        assert!(closed(&mut session));
        assert_eq!(
            Session::connect(dir.path(), &token, client()).err(),
            Some(Unreachable::Refused(Refusal::Token))
        );
        assert!(Session::connect(dir.path(), &next, client()).is_ok());
    }

    /// A new token replaces the old one for openings it meets halfway too:
    /// whatever presented the old token is refused, or closed with the
    /// rest, and never left connected. The token used to be checked and the
    /// connection registered under separate locks, and a replacement in
    /// between left that connection open.
    #[test]
    fn a_token_replaced_while_clients_open_admits_none_with_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        for round in 0..40u64 {
            let old = policy::new_token();
            let channel = channel(dir.path(), &old);
            let start = Arc::new(Barrier::new(CONNECTIONS + 1));
            let openings: Vec<_> = (0..CONNECTIONS)
                .map(|_| {
                    let (dir, old, start) =
                        (dir.path().to_path_buf(), old.clone(), Arc::clone(&start));
                    std::thread::spawn(move || {
                        start.wait();
                        Session::connect(&dir, &old, client())
                    })
                })
                .collect();
            start.wait();
            // Each round replaces the token at another point of the openings.
            std::thread::sleep(Duration::from_micros(round * 150));
            channel.set_verifier(policy::verifier(&policy::new_token()));
            for opening in openings {
                if let Ok(mut session) = opening.join().unwrap() {
                    assert!(closed(&mut session), "round {round}: left open");
                }
            }
            assert!(channel.status().clients.is_empty(), "round {round}");
        }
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
        assert!(closed(&mut session));
        std::thread::sleep(Duration::from_millis(100));
        assert!(channel.take().is_empty());
        assert!(channel.status().clients.is_empty());
    }

    /// The tool takes a draft of up to `DRAFT_MAX` characters, and every one
    /// of them fits a request whatever escaping it takes. The channel once
    /// took 64 KiB per request, less than a draft of `DRAFT_MAX` letters,
    /// and such a draft ended the connection.
    #[test]
    fn the_longest_draft_reaches_the_app() {
        let chat = format!("c_{}", "a".repeat(20));
        for text in [
            "x".repeat(DRAFT_MAX),
            "\u{1}".repeat(DRAFT_MAX),
            "\"".repeat(DRAFT_MAX),
            "\u{10FFFF}".repeat(DRAFT_MAX),
        ] {
            assert!(line(&draft(chat.clone(), text)).len() <= REQUEST_LIMIT + 1);
        }
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        session
            .requests
            .send(
                &draft(chat, "x".repeat(DRAFT_MAX)),
                Instant::now() + ANSWER_TIME,
            )
            .unwrap();
        let incoming = requests(&channel, 1);
        assert!(matches!(
            &incoming[0].request.call,
            Call::WriteDraft(args) if args.text.len() == DRAFT_MAX
        ));
    }

    /// A request longer than the app reads fails alone, before it is
    /// written, and the connection carries the next one.
    #[test]
    fn a_request_too_long_is_refused_before_it_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        let huge = draft("c".repeat(REQUEST_LIMIT), String::new());
        let refused = session
            .requests
            .send(&huge, Instant::now() + ANSWER_TIME)
            .unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
        ask(&mut session, 2);
        assert_eq!(requests(&channel, 1)[0].request.id, 2);
        assert_eq!(channel.status().clients.len(), 1);
    }

    /// The relay's deadline covers writing the request: a send to an app
    /// that reads nothing gives up by it, and closes the connection it may
    /// have left half a line on. A deadline already past writes nothing.
    #[test]
    fn a_send_gives_up_by_its_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let (listener, port) = impostor_at(dir.path());
        let key = Key {
            secret: policy::new_secret(),
            port,
        };
        let writer = open(dir.path(), &key).unwrap();
        let (_deaf, _) = listener.accept().unwrap();
        let mut requests = Requests {
            writer,
            closed: false,
        };
        let small = Request {
            id: 1,
            call: Call::ListAccounts,
        };
        assert_eq!(
            requests.send(&small, Instant::now()).unwrap_err().kind(),
            std::io::ErrorKind::TimedOut
        );
        let big = draft(String::new(), "x".repeat(DRAFT_MAX * 5));
        let mut gave_up = None;
        for _ in 0..2000 {
            let began = Instant::now();
            if let Err(error) = requests.send(&big, began + Duration::from_millis(300)) {
                gave_up = Some((began.elapsed(), error.kind()));
                break;
            }
        }
        let (took, kind) = gave_up.expect("the buffers fill up");
        assert!(took < Duration::from_secs(2), "{took:?}");
        assert!(
            matches!(
                kind,
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ),
            "{kind:?}"
        );
        assert!(requests.closed());
        assert!(
            requests.send(&small, Instant::now() + ANSWER_TIME).is_err(),
            "closed"
        );
    }

    /// Answers wait for a client that does not read them, and while they
    /// wait it sends no more than its places allow: a request's place comes
    /// back only once its answer is on the connection. It used to come back
    /// as the answer was queued, and a client that never read had the app
    /// queue answers without end.
    #[test]
    fn a_client_that_does_not_read_gets_no_more_than_its_places() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        const ASKED: u64 = 5 * IN_FLIGHT as u64;
        for id in 0..ASKED {
            ask(&mut session, id);
        }
        // Each request is answered at once, with far more than the
        // connection's buffers hold, and nobody reads the answers yet: only
        // as many requests as fit beside the answers written come in.
        let big = Outcome::Ok(serde_json::json!({"text": "x".repeat(REPLY_LIMIT - 1024)}));
        let mut seen = 0;
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            for incoming in channel.take() {
                answer(&channel, &incoming, big.clone());
                seen += 1;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(seen >= IN_FLIGHT, "{seen}");
        assert!(
            seen < 2 * IN_FLIGHT,
            "{seen} requests read from a client that reads nothing"
        );
        // Once the client reads, the answers go and the rest of its requests
        // come, none lost.
        let reading = std::thread::spawn(move || {
            session.replies.wait_at_most(ANSWER_TIME);
            let mut ids: Vec<u64> = (0..ASKED)
                .map(|_| session.replies.receive().unwrap().id)
                .collect();
            ids.sort_unstable();
            ids
        });
        assert!(eventually(|| {
            for incoming in channel.take() {
                answer(&channel, &incoming, no_accounts());
                seen += 1;
            }
            seen == ASKED as usize
        }));
        assert_eq!(reading.join().unwrap(), (0..ASKED).collect::<Vec<_>>());
    }

    /// The requests a connection left when it closed never reach the
    /// interface thread.
    #[test]
    fn requests_of_a_closed_connection_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        for id in 1..=3 {
            ask(&mut session, id);
        }
        assert!(eventually(|| channel.queued() == 3));
        drop(session);
        assert!(eventually(|| channel.status().clients.is_empty()));
        assert!(channel.take().is_empty());
    }

    #[test]
    fn take_at_most_leaves_the_rest_for_another_frame() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let woken = Arc::new(AtomicU64::new(0));
        let counting = Arc::clone(&woken);
        let channel = Channel::start(dir.path(), policy::verifier(&token), true, move || {
            counting.fetch_add(1, Ordering::Relaxed);
        })
        .unwrap();
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        for id in 1..=5 {
            ask(&mut session, id);
        }
        assert!(eventually(|| channel.queued() == 5));
        // The reader wakes the interface just after it queues a request.
        std::thread::sleep(Duration::from_millis(100));
        let before = woken.load(Ordering::Relaxed);
        let first = channel.take_at_most(2);
        assert_eq!(
            first
                .iter()
                .map(|incoming| incoming.request.id)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(
            woken.load(Ordering::Relaxed),
            before + 1,
            "woken for the rest"
        );
        assert_eq!(channel.take_at_most(10).len(), 3);
        assert_eq!(woken.load(Ordering::Relaxed), before + 1);
    }

    /// An answer longer than the relay reads would end the connection there;
    /// it goes as an error, and the connection stays.
    #[test]
    fn an_answer_past_the_limit_goes_as_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        ask(&mut session, 1);
        let incoming = requests(&channel, 1);
        answer(
            &channel,
            &incoming[0],
            Outcome::Ok(serde_json::json!({"text": "x".repeat(REPLY_LIMIT)})),
        );
        session.replies.wait_at_most(ANSWER_TIME);
        let reply = session.replies.receive().unwrap();
        assert!(matches!(
            reply.outcome,
            Outcome::Error(ToolError {
                code: ErrorCode::Internal,
                ..
            })
        ));
        ask(&mut session, 2);
        answer(&channel, &requests(&channel, 1)[0], no_accounts());
        assert_eq!(session.replies.receive().unwrap().id, 2);
    }

    #[test]
    fn a_program_without_the_secret_never_gets_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let (impostor, port) = impostor_at(dir.path());
        write_key(
            dir.path(),
            &Key {
                secret: policy::new_secret(),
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
        let heard = String::from_utf8(heard.join().unwrap()).unwrap();
        assert!(!heard.contains(&token), "the token never leaves");
        // All it heard is the challenge.
        let _: Challenge = serde_json::from_str(heard.trim_end()).unwrap();
    }

    /// A program at the port of a run that ended may have heard the app
    /// answer a challenge, or know the run's secret as the app used to send
    /// it: neither answers a new challenge, so it never gets the token. The
    /// app's proof used to be the secret itself, the same on every
    /// connection, so whatever heard it once could replay it.
    #[test]
    fn a_replayed_proof_never_gets_the_token() {
        let run = tempfile::tempdir().unwrap();
        let _app = channel(run.path(), &policy::new_token());
        let key = key_in(run.path());
        let heard_nonce = policy::new_secret();
        let heard: ServerHello =
            serde_json::from_str(&answer_to(run.path(), &heard_nonce).unwrap()).unwrap();
        assert_eq!(
            heard.proof,
            proof(
                &secret_bytes(&key.secret).unwrap(),
                &secret_bytes(&heard_nonce).unwrap()
            )
        );
        for replayed in [heard.proof, key.secret.clone()] {
            let stale = tempfile::tempdir().unwrap();
            let (impostor, port) = impostor_at(stale.path());
            write_key(
                stale.path(),
                &Key {
                    secret: key.secret.clone(),
                    port,
                },
            )
            .unwrap();
            let listening = std::thread::spawn(move || {
                let (mut stream, _) = impostor.accept().unwrap();
                stream
                    .write_all(
                        line(&ServerHello {
                            protocol: PROTOCOL,
                            proof: replayed,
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
                Session::connect(stale.path(), &token, client()).err(),
                Some(Unreachable::NotRunning)
            );
            let heard = String::from_utf8(listening.join().unwrap()).unwrap();
            assert!(!heard.contains(&token), "the token never leaves");
            let challenge: Challenge = serde_json::from_str(heard.trim_end()).unwrap();
            assert_ne!(challenge.nonce, heard_nonce, "a challenge of its own");
        }
    }

    /// The app answers each challenge with a proof of its own and never
    /// with its secret, and answers nothing that is not a challenge it can
    /// read.
    #[test]
    fn each_challenge_has_its_own_proof_and_the_secret_stays_home() {
        let run = tempfile::tempdir().unwrap();
        let _app = channel(run.path(), &policy::new_token());
        let secret = key_in(run.path()).secret;
        let first = answer_to(run.path(), &policy::new_secret()).unwrap();
        let second = answer_to(run.path(), &policy::new_secret()).unwrap();
        assert!(!first.contains(&secret) && !second.contains(&secret));
        let proof_of = |text: &str| serde_json::from_str::<ServerHello>(text).unwrap().proof;
        assert_ne!(proof_of(&first), proof_of(&second));
        // Multibyte text the length of a nonce would have split a character
        // in the hex decoder, which panics there.
        let split = format!("a{}a", "\u{e9}".repeat(31));
        assert_eq!(split.len(), SECRET_BYTES * 2);
        assert_eq!(secret_bytes(&split), None);
        let (short, unhex_like) = ("a".repeat(63), "g".repeat(64));
        for nonce in [
            "",
            "zz",
            short.as_str(),
            unhex_like.as_str(),
            split.as_str(),
        ] {
            assert_eq!(answer_to(run.path(), nonce), None, "{nonce:?}");
        }
        assert!(answer_to(run.path(), &policy::new_secret()).is_some());
    }

    /// Openings take places among the connections before their thread
    /// starts, and each ends by one deadline however slowly its bytes come.
    /// Openings used to count for nothing, and each read had a timeout of
    /// its own, so a program trickling bytes kept its thread forever.
    #[test]
    fn openings_hold_places_and_end_by_their_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let _idle: Vec<Stream> = (0..CONNECTIONS - 1).map(|_| raw(dir.path())).collect();
        let mut trickle = raw(dir.path());
        let began = Instant::now();
        let trickling = std::thread::spawn(move || {
            let challenge = line(&Challenge {
                protocol: PROTOCOL,
                nonce: policy::new_secret(),
            });
            for byte in challenge.as_bytes() {
                if trickle.write_all(&[*byte]).is_err() {
                    return Some(began.elapsed());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            None
        });
        // Every place is taken: one more is closed without a word.
        std::thread::sleep(Duration::from_millis(200));
        assert!(ended(&mut raw(dir.path()), Duration::from_millis(500)));
        let cut = trickling.join().unwrap().expect("the trickle is cut");
        assert!(cut < OPENING_TIME + Duration::from_millis(1500), "{cut:?}");
        // Their places came back, whichever way each opening ended.
        let mut sessions = Vec::new();
        assert!(eventually(|| {
            sessions.extend(Session::connect(dir.path(), &token, client()).ok());
            sessions.len() == CONNECTIONS
        }));
        assert_eq!(channel.status().clients.len(), CONNECTIONS);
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
        assert_eq!(
            Session::connect(dir.path(), &token, client()).err(),
            Some(Unreachable::Closed)
        );
        drop(sessions);
    }

    /// Records what the channel logs, for the test that reads it.
    struct Capture(Mutex<Vec<String>>);

    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }

        fn log(&self, record: &log::Record<'_>) {
            if record.target().contains("mcp") {
                lock(&self.0).push(record.args().to_string());
            }
        }

        fn flush(&self) {}
    }

    static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));

    /// A client names itself, and the log goes with bug reports: its name
    /// is never in it.
    #[test]
    fn the_log_never_names_a_client() {
        static INSTALLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        assert!(
            *INSTALLED.get_or_init(|| log::set_logger(&CAPTURE).is_ok()),
            "another logger came first"
        );
        log::set_max_level(log::LevelFilter::Trace);
        let name = format!("Client {}", &policy::new_secret()[..16]);
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = Session::connect(
            dir.path(),
            &token,
            ClientInfo {
                name: name.clone(),
                version: name.clone(),
            },
        )
        .unwrap();
        ask(&mut session, 1);
        assert_eq!(requests(&channel, 1)[0].client, name, "the app has it");
        drop(session);
        assert!(eventually(|| channel.status().clients.is_empty()));
        std::thread::sleep(Duration::from_millis(200));
        let logged = lock(&CAPTURE.0).join("\n");
        assert!(logged.contains("assistant connected"), "{logged}");
        assert!(!logged.contains(&name[7..]), "{logged}");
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
        let key = key_in(dir.path());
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
