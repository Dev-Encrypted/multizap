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
//! connection has a reader and a writer. An opening takes one of
//! [`OPENINGS`] threads as it is accepted, before its thread starts, and its
//! whole opening runs by one deadline; with all of them taken, a new
//! connection lets the oldest opening go. Openings never take the place of
//! a connected client: only an admitted connection counts among
//! [`CONNECTIONS`]. Requests queue for the interface thread, which the waker
//! wakes; replies go back through the connection's writer, so a client that
//! stops reading never holds up the interface. A request holds one of its
//! connection's [`IN_FLIGHT`] places until its reply is written to the
//! connection, which bounds what waits on either side.
//!
//! On Windows any program on the computer reaches the port, without the
//! token or `mcp.key`. Letting the oldest opening go, one the app has not
//! answered yet first, means idle connections cannot lock the relay out, as
//! they could while openings took the connected clients' places. A program
//! that answers challenges as fast as it can may still let a relay's opening
//! go now and then, which fails that one call; the next call opens again.
//!
//! Turning a connection away or refusing it is any local program's to
//! cause, so the log, which goes with bug reports, says so at most once a
//! minute at a level that ships.

use std::collections::{BTreeMap, HashMap, VecDeque};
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

/// The most clients connected at once.
pub const CONNECTIONS: usize = 4;

/// The most openings in progress at once, each on a thread of its own. They
/// never take a connected client's place. With all of them taken, a new
/// connection lets the oldest go, one not answered yet first: the relay's
/// own opening takes milliseconds.
pub const OPENINGS: usize = 16;

/// How often at most a line that ships says connections were turned away or
/// refused, which any program on this computer can cause at will.
const LOG_EVERY: Duration = Duration::from_secs(60);

/// How long the app waits for a client to take a reply, all of it, before
/// letting the connection go: one deadline for the whole reply, so a client
/// that takes a few bytes at a time cannot stretch it.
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

/// Counts something any local program may cause at will, for a line that
/// ships at most every [`LOG_EVERY`]: the first time, then with how many
/// came since the line before. The log goes with bug reports, and a line
/// for each would let any program fill it.
struct Tally(Mutex<(Option<Instant>, u64)>);

impl Tally {
    const fn new() -> Self {
        Self(Mutex::new((None, 0)))
    }

    /// Counts one; `Some` with how many since the last line, this one
    /// included, when a line is due.
    fn count(&self) -> Option<u64> {
        self.count_at(Instant::now())
    }

    fn count_at(&self, now: Instant) -> Option<u64> {
        let mut tally = lock(&self.0);
        let (last, since) = &mut *tally;
        *since += 1;
        if last.is_some_and(|last| now.saturating_duration_since(last) < LOG_EVERY) {
            return None;
        }
        *last = Some(now);
        Some(std::mem::take(since))
    }
}

/// Connections let go while opening, or closed with every place taken. For
/// the whole process, as the log is.
static TURNED_AWAY: Tally = Tally::new();
/// Openings refused, whatever the reason.
static REFUSED: Tally = Tally::new();

/// Logs a connection turned away: each at debug, and at `level`, which
/// ships, at most once every [`LOG_EVERY`].
fn turned_away(level: log::Level, why: &str) {
    log::debug!("assistant connection turned away: {why}");
    if let Some(count) = TURNED_AWAY.count() {
        log::log!(
            level,
            "assistant connections turned away: {count} since this was last logged (latest: \
             {why})"
        );
    }
}

/// Logs a refused opening, as [`turned_away`] does.
fn refused(reason: Refusal) {
    log::debug!("assistant connection refused: {reason:?}");
    if let Some(count) = REFUSED.count() {
        log::info!(
            "assistant connections refused: {count} since this was last logged (latest: \
             {reason:?})"
        );
    }
}

/// A tool call from a client, for the interface thread.
#[derive(Debug)]
pub struct Incoming {
    pub connection: u64,
    pub client: String,
    pub request: Request,
    pub caller: Caller,
}

/// Whether the connection a call came on has closed. The interface thread
/// holds a call while it waits for an archive, and drops one whose
/// connection closed rather than ask the archive for it or answer it:
/// nobody would take the answer.
#[derive(Clone, Debug)]
pub struct Caller(Arc<AtomicBool>);

impl Caller {
    pub fn gone(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// A caller whose connection closes when `gone` is set.
    #[cfg(test)]
    pub(crate) fn for_tests(gone: Arc<AtomicBool>) -> Self {
        Self(gone)
    }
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
    /// Set when the connection closes: its reader polls it, since on
    /// Windows a shutdown from another handle does not wake a read that
    /// blocks, and its calls' [`Caller`]s read it.
    closed: Arc<AtomicBool>,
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
        self.closed.store(true, Ordering::Relaxed);
        self.gate.close();
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// Everything that decides who is admitted, under one lock: the token is
/// checked and a connection registered in the same hold of it that a new
/// token takes to close the old one's connections.
struct State {
    verifier: String,
    /// Admitted connections, no more than [`CONNECTIONS`].
    connections: HashMap<u64, Connection>,
    /// Openings in progress, by id and so oldest first. One let go for a
    /// newer one leaves at once, though its thread may take a moment to end.
    openings: BTreeMap<u64, Opening>,
    /// Threads of openings, those let go included: no more than
    /// [`OPENINGS`].
    opening_threads: usize,
    /// Requests of open connections only: a connection that closes takes its
    /// own out.
    incoming: VecDeque<Incoming>,
    last_refused: Option<i64>,
}

/// An opening in progress.
struct Opening {
    /// Another handle on the stream, to let the opening go from the
    /// accepting thread.
    stream: Stream,
    /// Set to let the opening go: its reads poll it.
    let_go: Arc<AtomicBool>,
    /// Whether the app answered its challenge. One it has not is let go
    /// first: a program that only opens connections never gets that far,
    /// and the relay gets there at once.
    answered: bool,
}

impl Opening {
    /// Ends the opening soon: shutting the stream down tells the peer, and
    /// the flag ends the opening's read, which on Windows a shutdown from
    /// another handle does not wake.
    fn let_go(&self) {
        self.let_go.store(true, Ordering::Relaxed);
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl State {
    fn close_every(&mut self) {
        for (_, connection) in self.connections.drain() {
            connection.close();
        }
        self.incoming.clear();
    }

    /// The opening to let go for a new one: the oldest not answered yet,
    /// else the oldest.
    fn oldest_opening(&self) -> Option<u64> {
        self.openings
            .iter()
            .find(|(_, opening)| !opening.answered)
            .or_else(|| self.openings.iter().next())
            .map(|(id, _)| *id)
    }

    /// Gives back the thread of opening `id`.
    fn end_opening(&mut self, id: u64) {
        self.openings.remove(&id);
        self.opening_threads -= 1;
    }
}

struct Shared {
    state: Mutex<State>,
    /// Signalled under `state` when an opening's thread is done with it.
    ended: Condvar,
    enabled: AtomicBool,
    /// The run's secret, as `mcp.key` holds it in hex.
    secret: Vec<u8>,
    stopping: AtomicBool,
    next: AtomicU64,
    wake: Box<dyn Fn() + Send + Sync>,
    /// How long a reply may take to write: [`WRITE_TIME`], shorter in tests.
    write_time: Duration,
    /// Holds openings at a moment a test chooses.
    #[cfg(test)]
    hook: Mutex<Option<(Moment, Hook)>>,
    /// Readers of admitted connections still running, for tests.
    #[cfg(test)]
    readers: std::sync::atomic::AtomicUsize,
}

/// What a test runs where it holds openings.
#[cfg(test)]
type Hook = Arc<dyn Fn() + Send + Sync>;

/// A thread among [`OPENINGS`], taken as a connection is accepted and given
/// back when its opening ends, however it ends. An admitted connection keeps
/// the thread as its reader, and counts among [`CONNECTIONS`] instead.
struct Place {
    shared: Option<Arc<Shared>>,
    /// The connection's id, admitted or not.
    id: u64,
    /// Set when the opening is let go.
    let_go: Arc<AtomicBool>,
}

impl Place {
    /// A thread for an opening on `stream`. While all are taken it lets the
    /// oldest opening go and waits for its thread to end, which takes as long
    /// as the opening's read polls at most. `None` once the channel is
    /// stopping.
    fn take(shared: &Arc<Shared>, stream: &Stream) -> Option<Self> {
        let handle = stream.try_clone().ok()?;
        let mut state = lock(&shared.state);
        while state.opening_threads >= OPENINGS {
            if shared.stopping.load(Ordering::Relaxed) {
                return None;
            }
            // One opening let go per thread wanted: while the thread of one
            // let go before has not ended, letting more go would gain nothing.
            if state.openings.len() >= state.opening_threads
                && let Some(oldest) = state.oldest_opening()
                && let Some(opening) = state.openings.remove(&oldest)
            {
                opening.let_go();
                turned_away(log::Level::Info, &format!("{OPENINGS} openings at once"));
            }
            state = shared
                .ended
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        if shared.stopping.load(Ordering::Relaxed) {
            return None;
        }
        let id = shared.next.fetch_add(1, Ordering::Relaxed);
        let let_go = Arc::new(AtomicBool::new(false));
        state.openings.insert(
            id,
            Opening {
                stream: handle,
                let_go: Arc::clone(&let_go),
                answered: false,
            },
        );
        state.opening_threads += 1;
        Some(Self {
            shared: Some(Arc::clone(shared)),
            id,
            let_go,
        })
    }

    /// Notes that the app answered the opening's challenge.
    fn answered(&self) {
        if let Some(shared) = &self.shared
            && let Some(opening) = lock(&shared.state).openings.get_mut(&self.id)
        {
            opening.answered = true;
        }
    }

    /// Whether the opening is still in progress, not let go for a newer one.
    fn open(&self, state: &State) -> bool {
        state.openings.contains_key(&self.id)
    }

    /// Hands the thread to the connection being registered in `state`.
    fn admitted(mut self, state: &mut State) {
        if let Some(shared) = self.shared.take() {
            state.end_opening(self.id);
            shared.ended.notify_all();
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.take() {
            lock(&shared.state).end_opening(self.id);
            shared.ended.notify_all();
        }
    }
}

/// Where a test may hold an opening.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moment {
    /// The relay's hello, with its token, is read, and nothing is decided.
    BeforeDecision,
    /// The opening is admitted and registered, and its welcome not written.
    AfterDecision,
}

/// Runs the test's hook if it waits at `moment`.
#[cfg(test)]
fn reached(shared: &Shared, moment: Moment) {
    let hook = lock(&shared.hook).clone();
    if let Some((at, hook)) = hook
        && at == moment
    {
        hook();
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
        Self::start_with(dir, verifier, enabled, WRITE_TIME, wake)
    }

    /// [`Channel::start`], giving each reply `write_time` to be written.
    fn start_with(
        dir: &Path,
        verifier: String,
        enabled: bool,
        write_time: Duration,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        private_folder(dir)?;
        let (listener, port) = bind(dir)?;
        let secret = policy::new_secret();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                verifier,
                connections: HashMap::new(),
                openings: BTreeMap::new(),
                opening_threads: 0,
                incoming: VecDeque::new(),
                last_refused: None,
            }),
            ended: Condvar::new(),
            enabled: AtomicBool::new(enabled),
            secret: secret_bytes(&secret).expect("a fresh secret"),
            stopping: AtomicBool::new(false),
            next: AtomicU64::new(1),
            wake: Box::new(wake),
            write_time,
            #[cfg(test)]
            hook: Mutex::new(None),
            #[cfg(test)]
            readers: std::sync::atomic::AtomicUsize::new(0),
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

    /// Says whether any account shares its chats. While none does, openings
    /// are refused as `disabled`, and turning the last one off closes every
    /// connection admitted, along with the requests they left and the
    /// replies not yet written, as a new token does.
    pub fn set_enabled(&self, enabled: bool) {
        // Called every frame: the lock is taken only for a change.
        if self.shared.enabled.load(Ordering::Relaxed) == enabled {
            return;
        }
        {
            // Under the lock admission decides by, so an opening either sees
            // the change or is admitted before it and closed here.
            let mut state = lock(&self.shared.state);
            let was = self.shared.enabled.swap(enabled, Ordering::Relaxed);
            if !was || enabled {
                return;
            }
            state.close_every();
        }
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

    /// How many threads openings hold, and how many of those openings are
    /// still in progress.
    #[cfg(test)]
    fn openings(&self) -> (usize, usize) {
        let state = lock(&self.shared.state);
        (state.opening_threads, state.openings.len())
    }

    /// How many readers of admitted connections are still running.
    #[cfg(test)]
    fn readers(&self) -> usize {
        self.shared.readers.load(Ordering::Relaxed)
    }

    /// Has every opening run `hook` at `moment`.
    #[cfg(test)]
    fn hold_at(&self, moment: Moment, hook: impl Fn() + Send + Sync + 'static) {
        *lock(&self.shared.hook) = Some((moment, Arc::new(hook)));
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
        {
            let mut state = lock(&self.shared.state);
            state.close_every();
            for opening in state.openings.values() {
                opening.let_go();
            }
        }
        self.shared.ended.notify_all();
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
        // The thread is counted before it exists, so programs that never
        // finish an opening cannot pile up threads.
        let Some(place) = Place::take(&shared, &stream) else {
            let _ = stream.shutdown(Shutdown::Both);
            if shared.stopping.load(Ordering::Relaxed) {
                break;
            }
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
            turned_away(log::Level::Warn, &format!("no thread to serve it: {error}"));
        }
    }
}

/// A connection's reading end. While it has a deadline, each read waits only
/// for what is left of it, so a peer that trickles bytes cannot stretch the
/// opening past it.
struct Timed {
    stream: Stream,
    deadline: Option<Instant>,
    /// On the app's end, which this lets go, from the opening on: the stream
    /// does not block, and reads poll it and this. On Windows a shutdown
    /// from another handle does not wake a read that blocks, and a reader
    /// that blocked would hold its thread until the peer let go.
    let_go: Option<Arc<AtomicBool>>,
}

/// How long an opening's read first waits between polls, doubling up to
/// [`POLL_MOST`]: the relay's next line comes within a millisecond or two.
const POLL_FIRST: Duration = Duration::from_millis(1);
const POLL_MOST: Duration = Duration::from_millis(10);
/// The longest an admitted connection's reader waits between polls. A
/// request after a pause waits at most this long to be read, and a
/// connection closed from here frees its reader as soon; an idle client
/// costs ten wakes a second.
const POLL_IDLE: Duration = Duration::from_millis(100);

impl Timed {
    /// The relay's end of an opening: reads block, until the deadline.
    fn opening(stream: Stream, deadline: Instant) -> Self {
        Self {
            stream,
            deadline: Some(deadline),
            let_go: None,
        }
    }

    /// The app's end of an opening, which `let_go` ends within a poll.
    fn polled(stream: Stream, deadline: Instant, let_go: Arc<AtomicBool>) -> std::io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            deadline: Some(deadline),
            let_go: Some(let_go),
        })
    }

    /// Lifts the deadline: from here an answer may take as long as a search
    /// does. The relay's end blocks on reads from here; the app's end goes on
    /// polling, so closing the connection still ends its reader.
    fn settle(&mut self) -> std::io::Result<()> {
        self.deadline = None;
        if self.let_go.is_some() {
            return Ok(());
        }
        self.stream.set_read_timeout(None)
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // The relay's end, once settled: a read that blocks.
        if self.deadline.is_none() && self.let_go.is_none() {
            return self.stream.read(buf);
        }
        let most = if self.deadline.is_some() {
            POLL_MOST
        } else {
            POLL_IDLE
        };
        let mut pause = POLL_FIRST;
        loop {
            let left = match self.deadline {
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(std::io::ErrorKind::TimedOut.into());
                    }
                    left
                }
                None => most,
            };
            let Some(let_go) = &self.let_go else {
                self.stream.set_read_timeout(Some(left))?;
                return self.stream.read(buf);
            };
            if let_go.load(Ordering::Relaxed) {
                return Err(std::io::ErrorKind::ConnectionAborted.into());
            }
            match self.stream.read(buf) {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(pause.min(left));
                    pause = (pause * 2).min(most);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                read => return read,
            }
        }
    }
}

/// A writer whose writes can be made to give up.
trait WriteTimeout: Write {
    fn set_write_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()>;

    /// Waits up to `wait` for room to write, after a write found none.
    fn wait_for_room(&self, wait: Duration) {
        std::thread::sleep(wait);
    }
}

impl WriteTimeout for Stream {
    fn set_write_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        Stream::set_write_timeout(self, timeout)
    }

    /// Wakes as soon as the peer takes some of what was written, or the
    /// connection ends, rather than after a fixed pause. A local socket holds
    /// some 200 KiB on Linux but 8 KiB on macOS, where a 4 MiB reply took 512
    /// pauses, each a timer the system may let run late: on a busy Mac the
    /// reply missed its time while the client read it as fast as it came.
    /// Waiting for room moves it as fast as the client reads. On Windows the
    /// loopback takes far more at once, and the pause stays.
    #[cfg(unix)]
    fn wait_for_room(&self, wait: Duration) {
        use std::os::fd::AsRawFd;
        let mut room = libc::pollfd {
            fd: self.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        // Rounded up: a wait of less than a millisecond is not one of none.
        let millis =
            libc::c_int::try_from(wait.as_micros().div_ceil(1000)).unwrap_or(libc::c_int::MAX);
        // SAFETY: one pollfd, alive for the call, on a descriptor the stream
        // owns for as long as `self` lives.
        if unsafe { libc::poll(&mut room, 1, millis) } < 0 {
            // Interrupted, or no poll at all: the pause it replaces.
            std::thread::sleep(wait);
        }
    }
}

/// Writes `text` whole by `deadline`. Each write waits only for what is left
/// of it, so a peer that takes a few bytes at a time cannot stretch the
/// write past it, as one timeout set for the whole text let it.
fn write_by(stream: &mut impl WriteTimeout, text: &str, deadline: Instant) -> std::io::Result<()> {
    let mut rest = text.as_bytes();
    let mut pause = POLL_FIRST;
    while !rest.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        // A zero timeout is an error to set, and none at all is no deadline.
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        stream.set_write_timeout(Some(left))?;
        match stream.write(rest) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(written) => {
                rest = &rest[written..];
                pause = POLL_FIRST;
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            // A stream that does not block has no room yet: the app's end
            // may not, since on Linux and macOS its reader's mode reaches
            // every handle. One that blocks gave up waiting. Either way the
            // next round tries again with what is left, once there is room
            // or the pause is over, or times out.
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                stream.wait_for_room(pause.min(left));
                pause = (pause * 2).min(POLL_MOST);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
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

fn serve(stream: Stream, shared: &Arc<Shared>, place: Place, deadline: Instant) {
    let Some(Admitted {
        id,
        client,
        gate,
        caller,
        mut reader,
    }) = admit(&stream, shared, place, deadline)
    else {
        let _ = stream.shutdown(Shutdown::Both);
        return;
    };
    #[cfg(test)]
    shared.readers.fetch_add(1, Ordering::Relaxed);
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
            caller: caller.clone(),
        });
        drop(state);
        (shared.wake)();
    }
    forget(shared, id);
    #[cfg(test)]
    shared.readers.fetch_sub(1, Ordering::Relaxed);
    log::info!("assistant disconnected");
    (shared.wake)();
}

/// Lets connection `id` go: closes it and drops the requests it left. The
/// reader and the writer may both call it, and the second finds nothing.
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
    /// Every place among [`CONNECTIONS`] is taken: closed without a word.
    Full,
    /// Let go for a newer opening, which counted it.
    LetGo,
    /// The channel is closing.
    Stopping,
}

/// The opening, all by `deadline`: the relay's challenge, the app's proof,
/// the relay's token. On success the connection is registered among
/// [`CONNECTIONS`] and its writer started, and `place`'s thread goes on as
/// its reader; otherwise the thread is given back.
fn admit(
    stream: &Stream,
    shared: &Arc<Shared>,
    place: Place,
    deadline: Instant,
) -> Option<Admitted> {
    let mut writer = stream.try_clone().ok()?;
    // The opening's deadline goes on the reader's own handle, and settling
    // it there lifts it: on Windows a cloned socket keeps its own timeouts,
    // and one left on it would end the connection as soon as an answer took
    // longer than the opening.
    let mut reader = BufReader::new(
        Timed::polled(
            stream.try_clone().ok()?,
            deadline,
            Arc::clone(&place.let_go),
        )
        .ok()?,
    );
    let challenge: Challenge =
        serde_json::from_str(&read_line(&mut reader, OPENING_LIMIT)?).ok()?;
    let nonce = secret_bytes(&challenge.nonce)?;
    let answer = ServerHello {
        protocol: PROTOCOL,
        proof: proof(&shared.secret, &nonce),
    };
    write_by(&mut writer, &line(&answer), deadline).ok()?;
    place.answered();
    let hello: ClientHello = serde_json::from_str(&read_line(&mut reader, OPENING_LIMIT)?).ok()?;
    let name = client_name(&hello.client.name);
    let (replies, outgoing) = mpsc::sync_channel::<String>(IN_FLIGHT);
    let gate = Arc::<Gate>::default();
    let id = place.id;
    let connection = Connection {
        client: Client {
            name: name.clone(),
            since: crate::util::now(),
        },
        stream: stream.try_clone().ok()?,
        replies,
        gate: Arc::clone(&gate),
        // The flag the opening's reads already poll: closing the connection
        // ends its reader the same way from here on.
        closed: Arc::clone(&place.let_go),
    };
    let caller = Caller(Arc::clone(&place.let_go));
    #[cfg(test)]
    reached(shared, Moment::BeforeDecision);
    // The settings page shows the second of the last refusal, so a program
    // refusing in a loop wakes the interface once a second at most.
    let mut seen_refused = false;
    let verdict = {
        let mut state = lock(&shared.state);
        let verdict = if shared.stopping.load(Ordering::Relaxed) {
            Verdict::Stopping
        } else if !place.open(&state) {
            Verdict::LetGo
        } else if hello.protocol != PROTOCOL {
            Verdict::Refused(Refusal::Protocol)
        } else if !policy::token_matches(&state.verifier, &hello.token) {
            let now = Some(crate::util::now());
            seen_refused = state.last_refused != now;
            state.last_refused = now;
            Verdict::Refused(Refusal::Token)
        } else if !shared.enabled.load(Ordering::Relaxed) {
            Verdict::Refused(Refusal::Disabled)
        } else if state.connections.len() >= CONNECTIONS {
            Verdict::Full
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
        Verdict::Stopping | Verdict::LetGo => return None,
        Verdict::Full => {
            turned_away(
                log::Level::Info,
                &format!("{CONNECTIONS} already connected"),
            );
            return None;
        }
        Verdict::Refused(reason) => {
            if seen_refused {
                (shared.wake)();
            }
            refused(reason);
            let _ = write_by(&mut writer, &line(&Admission::Refused { reason }), deadline);
            return None;
        }
    }
    #[cfg(test)]
    reached(shared, Moment::AfterDecision);
    let welcome = line(&Admission::Welcome {
        protocol: PROTOCOL,
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
    });
    // The reader goes on polling, and the writer may not block: on Linux and
    // macOS a handle's blocking mode reaches its clones, and making the
    // writer block would make the reader block too, which closing the
    // connection could then not end on Windows, where the mode may be
    // shared as well. `write_by` writes either way.
    let started = write_by(&mut writer, &welcome, deadline).is_ok()
        && reader.get_mut().settle().is_ok()
        && write_replies(writer, outgoing, Arc::clone(&gate), Arc::clone(shared), id).is_ok();
    if !started {
        forget(shared, id);
        return None;
    }
    (shared.wake)();
    Some(Admitted {
        id,
        client: name,
        gate,
        caller,
        reader,
    })
}

/// What the reader of an admitted connection goes on with.
struct Admitted {
    id: u64,
    client: String,
    gate: Arc<Gate>,
    caller: Caller,
    reader: BufReader<Timed>,
}

/// Writes a connection's replies as the interface thread queues them, and
/// gives each request's place back once its reply is on the connection.
/// Each reply has [`Shared::write_time`] from when the writer takes it up,
/// however slowly the client reads. A reply it cannot write in that time
/// lets the connection go at once: its place among [`CONNECTIONS`] comes
/// back, and its reader ends at its next poll. Once the connection is
/// closed, the replies still queued are dropped unwritten.
fn write_replies(
    mut writer: Stream,
    outgoing: mpsc::Receiver<String>,
    gate: Arc<Gate>,
    shared: Arc<Shared>,
    id: u64,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("mcp-replies".to_owned())
        .spawn(move || {
            for reply in outgoing {
                if gate.closed.load(Ordering::Relaxed) {
                    break;
                }
                let deadline = Instant::now() + shared.write_time;
                if write_by(&mut writer, &reply, deadline).is_err() {
                    forget(&shared, id);
                    (shared.wake)();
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
    /// clients as it takes, or let the opening go for newer ones.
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

    /// How long a test waits for something that takes milliseconds on an
    /// idle machine, so a machine busy with other builds does not fail it.
    const PATIENCE: Duration = Duration::from_secs(30);

    /// Waits for the channel to queue `count` requests.
    fn requests(channel: &Channel, count: usize) -> Vec<Incoming> {
        let mut taken = Vec::new();
        let until = Instant::now() + PATIENCE;
        while Instant::now() < until {
            taken.extend(channel.take());
            if taken.len() >= count {
                return taken;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{} of {count} requests arrived", taken.len());
    }

    /// Waits until `done`, for [`PATIENCE`] at most.
    fn eventually(mut done: impl FnMut() -> bool) -> bool {
        let until = Instant::now() + PATIENCE;
        while Instant::now() < until {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        done()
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

    /// A bare connection to the channel, as any local program may open one,
    /// whose reads wait [`PATIENCE`] at most. The wait is set here, while the
    /// app cannot have closed the connection yet: macOS refuses to set an
    /// option on a socket whose other end has closed (`EINVAL`).
    fn raw(dir: &Path) -> Stream {
        let stream = open(dir, &key_in(dir)).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        stream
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

    /// Whether the other end closed `stream`, one of [`raw`]'s, within its
    /// wait, rather than saying something or keeping quiet. The wait cannot
    /// be set here: the app may have closed the connection long before.
    fn ended(stream: &mut Stream) -> bool {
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
    /// open and quiet. Its wait is set by [`connected`], while it was open,
    /// as [`raw`] sets a bare connection's.
    fn closed(session: &mut Session) -> bool {
        match session.replies.receive() {
            Ok(_) => false,
            Err(error) => !matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
        }
    }

    /// A client admitted with `token`, whose replies wait [`PATIENCE`] at
    /// most: set as it connects, before the app may close the connection.
    fn connected(dir: &Path, token: &str) -> Session {
        let mut session = Session::connect(dir, token, client()).unwrap();
        session.replies.wait_at_most(PATIENCE);
        session
    }

    /// What the app answers a challenge with `nonce` on a connection of
    /// its own, if anything. [`raw`] set the wait before the challenge, to
    /// which the app may answer by closing the connection.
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

    /// Turning the last account off closes every connection admitted, as a
    /// new token does: the requests they left go, the replies not yet
    /// written are dropped, and the channel goes on listening only to turn
    /// clients away. It used to turn new clients away and leave those
    /// connected reading.
    #[test]
    fn turning_the_last_account_off_closes_every_connection() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut deaf = connected(dir.path(), &token);
        let mut waiting = connected(dir.path(), &token);
        // Answers far longer than the connection's buffers hold, which a
        // client that does not read leaves queued.
        for id in 0..IN_FLIGHT as u64 {
            ask(&mut deaf, id);
        }
        let big = Outcome::Ok(serde_json::json!({"text": "x".repeat(REPLY_LIMIT - 1024)}));
        for incoming in requests(&channel, IN_FLIGHT) {
            answer(&channel, &incoming, big.clone());
        }
        ask(&mut waiting, 1);
        let taken = requests(&channel, 1);
        ask(&mut waiting, 2);
        assert!(eventually(|| channel.queued() == 1));

        channel.set_enabled(false);
        assert!(channel.status().clients.is_empty());
        assert!(taken[0].caller.gone(), "a call taken knows");
        assert!(channel.take().is_empty(), "the requests left go too");
        answer(&channel, &taken[0], no_accounts());
        assert!(closed(&mut waiting), "nothing more is written");
        // What was already on its way may still arrive, but not the rest.
        let written = std::iter::from_fn(|| deaf.replies.receive().ok()).count();
        assert!(written < IN_FLIGHT, "{written} queued replies written");
        assert_eq!(
            Session::connect(dir.path(), &token, client()).err(),
            Some(Unreachable::Refused(Refusal::Disabled))
        );
        assert!(eventually(|| channel.readers() == 0), "their readers end");
        channel.set_enabled(true);
        assert!(Session::connect(dir.path(), &token, client()).is_ok());
    }

    #[test]
    fn another_token_closes_the_connections_made_with_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = connected(dir.path(), &token);
        let next = policy::new_token();
        channel.set_verifier(policy::verifier(&next));
        assert!(closed(&mut session));
        assert_eq!(
            Session::connect(dir.path(), &token, client()).err(),
            Some(Unreachable::Refused(Refusal::Token))
        );
        assert!(Session::connect(dir.path(), &next, client()).is_ok());
    }

    /// Opens a client with `token` that the channel holds at `moment`, and
    /// replaces the channel's token while it is held. What the opening came
    /// to.
    fn replace_token_at(
        moment: Moment,
    ) -> (tempfile::TempDir, Channel, Result<Session, Unreachable>) {
        let dir = tempfile::tempdir().unwrap();
        let old = policy::new_token();
        let channel = channel(dir.path(), &old);
        let (held, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        let (holding, releasing) = (Arc::clone(&held), Arc::clone(&release));
        channel.hold_at(moment, move || {
            holding.wait();
            releasing.wait();
        });
        let path = dir.path().to_path_buf();
        let opening = std::thread::spawn(move || Session::connect(&path, &old, client()));
        held.wait();
        channel.set_verifier(policy::verifier(&policy::new_token()));
        release.wait();
        let outcome = opening.join().unwrap();
        (dir, channel, outcome)
    }

    /// An opening that read the old token and is decided after the token
    /// is replaced is refused. The token used to be checked and the
    /// connection registered under separate locks, and a replacement in
    /// between left that connection open; the test once reproduced that only
    /// by luck.
    #[test]
    fn an_opening_decided_after_the_token_is_replaced_is_refused() {
        let (_dir, channel, outcome) = replace_token_at(Moment::BeforeDecision);
        assert_eq!(outcome.err(), Some(Unreachable::Refused(Refusal::Token)));
        assert!(channel.status().clients.is_empty());
        assert!(channel.status().last_refused.is_some());
    }

    /// An opening admitted before the token is replaced is closed with the
    /// rest, before its welcome.
    #[test]
    fn an_opening_admitted_before_the_token_is_replaced_is_closed() {
        let (_dir, channel, outcome) = replace_token_at(Moment::AfterDecision);
        assert_eq!(outcome.err(), Some(Unreachable::Closed));
        assert!(channel.status().clients.is_empty());
    }

    #[test]
    fn a_request_past_the_limit_ends_the_connection() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut session = connected(dir.path(), &token);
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

    /// A peer that takes a few bytes a write, each after `step`, and gives up
    /// as a socket does when the timeout set runs out first.
    struct Trickle {
        step: Duration,
        timeout: std::cell::Cell<Option<Duration>>,
        took: usize,
    }

    impl Write for Trickle {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let timeout = self.timeout.get().expect("a timeout on every write");
            if timeout < self.step {
                std::thread::sleep(timeout);
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(self.step);
            let took = buf.len().min(8);
            self.took += took;
            Ok(took)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl WriteTimeout for Trickle {
        fn set_write_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
            assert_ne!(timeout, Some(Duration::ZERO), "an error to set");
            self.timeout.set(timeout);
            Ok(())
        }
    }

    /// A write that goes a few bytes at a time stops at its deadline. The
    /// timeout was set once for the whole text, and each partial write could
    /// wait all of it again: this one would have taken some six seconds.
    #[test]
    fn a_write_that_trickles_stops_at_its_deadline() {
        let mut trickle = Trickle {
            step: Duration::from_millis(50),
            timeout: std::cell::Cell::new(None),
            took: 0,
        };
        let began = Instant::now();
        let error = write_by(
            &mut trickle,
            &"x".repeat(1000),
            began + Duration::from_millis(500),
        )
        .unwrap_err();
        let took = began.elapsed();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(took < Duration::from_secs(2), "{took:?}");
        assert!(trickle.took > 0 && trickle.took < 1000, "{}", trickle.took);
        // A deadline already past writes nothing.
        let before = trickle.took;
        assert_eq!(
            write_by(&mut trickle, "x", Instant::now())
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::TimedOut
        );
        assert_eq!(trickle.took, before);
    }

    /// A channel whose replies have `write_time` each to be written.
    fn channel_writing_within(dir: &Path, token: &str, write_time: Duration) -> Channel {
        Channel::start_with(dir, policy::verifier(token), true, write_time, || {}).unwrap()
    }

    /// A client that takes its answer a little at a time is cut off once
    /// the answer's own time is up, and its place and its reader come back.
    /// Each write used to have the whole time again, so such a client kept
    /// its answer, and its place, for as long as it went on reading; and a
    /// writer that gave up left the reader blocked, which on Windows nothing
    /// but the client woke, holding the place and the thread.
    #[test]
    fn a_reply_that_trickles_out_ends_by_its_deadline_and_frees_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel_writing_within(dir.path(), &token, Duration::from_secs(1));
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        for id in 0..IN_FLIGHT as u64 {
            ask(&mut session, id);
        }
        // More than the system's buffers hold, which on Windows take a whole
        // answer at once while they have room for it.
        let text = "x".repeat(REPLY_LIMIT - 1024);
        let big = Outcome::Ok(serde_json::json!({ "text": text }));
        for incoming in requests(&channel, IN_FLIGHT) {
            answer(&channel, &incoming, big.clone());
        }
        // A kibibyte every 10 ms: the answers would take minutes.
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let reading = std::thread::spawn(move || {
            session.replies.wait_at_most(PATIENCE);
            let mut got = 0;
            let mut chunk = [0u8; 1024];
            while !stopping.load(Ordering::Relaxed) {
                match session.replies.reader.read(&mut chunk) {
                    Ok(read @ 1..) => got += read,
                    _ => break,
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            (session, got)
        });
        assert!(
            eventually(|| channel.status().clients.is_empty()),
            "its place came back while the client was still reading"
        );
        assert!(
            eventually(|| channel.readers() == 0),
            "and its reader ended"
        );
        stop.store(true, Ordering::Relaxed);
        let (mut session, mut got) = reading.join().unwrap();
        // What the system had already taken still arrives, but not all.
        let mut rest = Vec::new();
        let _ = session.replies.reader.read_to_end(&mut rest);
        got += rest.len();
        assert!(got < IN_FLIGHT * text.len(), "every answer went out");
    }

    /// A writer that gives up on a client that reads nothing lets the
    /// connection go at once, though the client keeps it open and its reader
    /// is waiting for the next request: on Windows the reader used to stay
    /// blocked, and the place with it, until the client closed.
    #[test]
    fn a_writer_that_gives_up_frees_the_place_and_the_reader() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel_writing_within(dir.path(), &token, Duration::from_secs(1));
        let mut session = Session::connect(dir.path(), &token, client()).unwrap();
        for id in 0..IN_FLIGHT as u64 {
            ask(&mut session, id);
        }
        let big = Outcome::Ok(serde_json::json!({"text": "x".repeat(REPLY_LIMIT - 1024)}));
        let incoming = requests(&channel, IN_FLIGHT);
        // Before the first answer: its time runs from there, and a busy
        // computer may take all of it to queue the rest.
        assert_eq!(channel.readers(), 1);
        for incoming in incoming {
            answer(&channel, &incoming, big.clone());
        }
        assert!(
            eventually(|| channel.status().clients.is_empty()),
            "its place came back"
        );
        assert!(
            eventually(|| channel.readers() == 0),
            "and its reader ended"
        );
        drop(session);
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
            // Before the hello, which the relay answers by closing: macOS
            // refuses to set an option on a socket closed at the other end.
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream
                .write_all(
                    line(&ServerHello {
                        protocol: PROTOCOL,
                        proof: policy::new_secret(),
                    })
                    .as_bytes(),
                )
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
                // Before the hello, as above.
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .write_all(
                        line(&ServerHello {
                            protocol: PROTOCOL,
                            proof: replayed,
                        })
                        .as_bytes(),
                    )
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

    /// Bare connections to the channel that say nothing, as any local
    /// program may open them.
    fn idle(dir: &Path, count: usize) -> Vec<Stream> {
        (0..count).map(|_| raw(dir)).collect()
    }

    /// Connections that open and say nothing never keep a client with the
    /// token out: openings do not take the connected clients' places, and a
    /// new connection lets the oldest opening go. Openings used to take
    /// those places, so four idle connections, made again every five
    /// seconds, kept every client out for good.
    #[test]
    fn idle_openings_never_keep_a_client_with_the_token_out() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let began = Instant::now();
        let mut held = idle(dir.path(), OPENINGS + CONNECTIONS);
        // While every idle connection is well within its opening's time.
        let sessions: Vec<Session> = (0..CONNECTIONS)
            .map(|_| Session::connect(dir.path(), &token, client()).unwrap())
            .collect();
        let took = began.elapsed();
        assert!(took < OPENING_TIME, "{took:?}");
        assert_eq!(channel.status().clients.len(), CONNECTIONS);
        // The oldest went for the newest, each client let one more go, and
        // the connected clients took no opening's thread.
        for stream in &mut held[..2 * CONNECTIONS] {
            assert!(ended(stream));
        }
        let (threads, _) = channel.openings();
        assert!(threads <= OPENINGS, "{threads}");
        drop(sessions);
    }

    /// However many connections open at once, openings hold no more than
    /// [`OPENINGS`] threads: each new one waits for the thread of the one it
    /// let go, which ends within a poll rather than at its deadline. On
    /// Windows a shutdown does not wake a read blocked on another handle, so
    /// that wait would last the whole opening's time.
    #[test]
    fn openings_take_no_more_threads_than_their_limit() {
        let dir = tempfile::tempdir().unwrap();
        let channel = channel(dir.path(), &policy::new_token());
        let began = Instant::now();
        let mut held = Vec::new();
        for _ in 0..3 * OPENINGS {
            held.push(raw(dir.path()));
            let (threads, openings) = channel.openings();
            assert!(
                threads <= OPENINGS && openings <= threads,
                "{threads} {openings}"
            );
        }
        for stream in &mut held[..2 * OPENINGS] {
            assert!(ended(stream));
        }
        // Waiting out the deadlines would take two openings' time.
        let took = began.elapsed();
        assert!(took < OPENING_TIME, "{took:?}");
        assert!(eventually(|| channel.openings() == (OPENINGS, OPENINGS)));
    }

    /// An opening the app has answered is let go only after those it has
    /// not: the relay gets that far at once, and a program that only opens
    /// connections never does.
    #[test]
    fn an_answered_opening_outlasts_idle_ones() {
        let dir = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel = channel(dir.path(), &token);
        let mut answered = raw(dir.path());
        answered
            .write_all(
                line(&Challenge {
                    protocol: PROTOCOL,
                    nonce: policy::new_secret(),
                })
                .as_bytes(),
            )
            .unwrap();
        // On the reader's own handle, as in `admit`.
        let reading = answered.try_clone().unwrap();
        reading.set_read_timeout(Some(PATIENCE)).unwrap();
        let mut reader = BufReader::new(reading);
        let _: ServerHello =
            serde_json::from_str(&read_line(&mut reader, OPENING_LIMIT).unwrap()).unwrap();
        let mut held = idle(dir.path(), OPENINGS);
        // The first idle one went for the last; the answered one stays.
        assert!(ended(&mut held[0]));
        answered
            .write_all(
                line(&ClientHello {
                    protocol: PROTOCOL,
                    token,
                    client: client(),
                })
                .as_bytes(),
            )
            .unwrap();
        let admission: Admission =
            serde_json::from_str(&read_line(&mut reader, OPENING_LIMIT).unwrap()).unwrap();
        assert!(matches!(admission, Admission::Welcome { .. }));
        assert_eq!(channel.status().clients.len(), 1);
    }

    /// An opening ends by one deadline however slowly its bytes come, and
    /// gives its thread back. Each read used to have a timeout of its own,
    /// so a program trickling bytes kept its thread forever.
    #[test]
    fn an_opening_ends_by_its_deadline_however_slowly_it_comes() {
        let dir = tempfile::tempdir().unwrap();
        let channel = channel(dir.path(), &policy::new_token());
        let mut trickle = raw(dir.path());
        let began = Instant::now();
        let trickling = std::thread::spawn(move || {
            // JSON may start with blanks: enough of them that the line would
            // take far longer than the opening may.
            let challenge = format!(
                "{}{}",
                " ".repeat(300),
                line(&Challenge {
                    protocol: PROTOCOL,
                    nonce: policy::new_secret(),
                })
            );
            for byte in challenge.as_bytes() {
                if trickle.write_all(&[*byte]).is_err() {
                    return Some(began.elapsed());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            None
        });
        let cut = trickling.join().unwrap().expect("the trickle is cut");
        // Writing it all would take some 39 seconds.
        assert!(cut < OPENING_TIME + Duration::from_secs(10), "{cut:?}");
        assert!(eventually(|| channel.openings() == (0, 0)));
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

    /// Records what the channel logs, for the tests that read it.
    struct Capture(Mutex<Vec<(log::Level, String)>>);

    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }

        fn log(&self, record: &log::Record<'_>) {
            if record.target().contains("mcp") {
                lock(&self.0).push((record.level(), record.args().to_string()));
            }
        }

        fn flush(&self) {}
    }

    static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));

    /// Captures every log line from here on, for the whole test process.
    fn capture() {
        static INSTALLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        assert!(
            *INSTALLED.get_or_init(|| log::set_logger(&CAPTURE).is_ok()),
            "another logger came first"
        );
        log::set_max_level(log::LevelFilter::Trace);
    }

    /// The lines captured since the first `from`.
    fn logged_since(from: usize) -> Vec<(log::Level, String)> {
        lock(&CAPTURE.0)[from..].to_vec()
    }

    /// A line that ships every [`LOG_EVERY`] at most, however many times it
    /// is counted, with how many came since the last.
    #[test]
    fn a_tally_logs_once_a_minute_with_the_count() {
        let tally = Tally::new();
        let start = Instant::now();
        assert_eq!(tally.count_at(start), Some(1));
        for _ in 0..100 {
            assert_eq!(tally.count_at(start + Duration::from_secs(30)), None);
        }
        assert_eq!(tally.count_at(start + LOG_EVERY), Some(101));
        assert_eq!(
            tally.count_at(start + LOG_EVERY + Duration::from_secs(1)),
            None
        );
    }

    /// Any program on the computer may open connections in a loop, to be let
    /// go while opening or refused for its token: a line that ships for each
    /// would fill the log. Each such line used to go at `info`.
    #[test]
    fn connections_turned_away_or_refused_in_a_loop_log_little() {
        capture();
        let from = lock(&CAPTURE.0).len();
        let dir = tempfile::tempdir().unwrap();
        let channel = channel(dir.path(), &policy::new_token());
        let mut held = idle(dir.path(), 3 * OPENINGS);
        for stream in &mut held[..2 * OPENINGS] {
            assert!(ended(stream));
        }
        for round in 0..2 * OPENINGS {
            assert_eq!(
                Session::connect(dir.path(), &policy::new_token(), client()).err(),
                Some(Unreachable::Refused(Refusal::Token)),
                "round {round}: {:?}",
                channel.openings()
            );
        }
        assert!(channel.status().last_refused.is_some());
        let logged = logged_since(from);
        let count = |shipped: bool, text: &str| {
            logged
                .iter()
                .filter(|(level, line)| {
                    (*level <= log::Level::Info) == shipped && line.contains(text)
                })
                .count()
        };
        // Other tests log through the same tallies meanwhile, and a minute
        // may turn while this one runs: two lines at most of each.
        assert!(count(true, "turned away") <= 2, "{logged:?}");
        assert!(count(true, "refused") <= 2, "{logged:?}");
        assert!(count(false, "turned away") >= 2 * OPENINGS, "{logged:?}");
        assert!(count(false, "refused") >= 2 * OPENINGS, "{logged:?}");
    }

    /// A client names itself, and the log goes with bug reports: its name
    /// is never in it.
    #[test]
    fn the_log_never_names_a_client() {
        capture();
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
        let logged = lock(&CAPTURE.0)
            .iter()
            .map(|(_, line)| line.as_str())
            .collect::<Vec<_>>()
            .join("\n");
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
