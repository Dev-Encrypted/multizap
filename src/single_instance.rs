//! One running MultiZap per user, through fastframe-instance.
//!
//! The crate holds the lock in the per-user runtime directory and serves the
//! private channel a later launch hands its request over (a socket only the
//! user can open, or a token-checked loopback port on Windows). MultiZap keeps
//! its verbs, its directory, and the `fastsapp:` prefix, so a new launch still
//! reaches an older MultiZap that is already running, and an older launch this
//! one. The slot is in MultiZap's own runtime directory, so it never meets a
//! ZapFast's. MultiZap neither listens on nor asks a fixed port, which a
//! ZapFast running beside it could hold: it never had copies from before the
//! lock to answer there. A second lock in the state directory guards the
//! linked accounts themselves, for the case the channel cannot be served.
//!
//! A launch that brings the running copy's window forward first hands it
//! what lets that window take the focus: the desktop gives it to the launch
//! the person just started, not to a copy running in the background (see
//! [`Prelude`]).

use std::path::Path;
use std::sync::{Arc, Mutex};

/// The slot's name and the prefix every request and reply carries on the
/// wire (`fastsapp:`), inherited from ZapFast and kept as the protocol
/// MultiZap releases speak to one another. It is internal: the slot lives in
/// MultiZap's own runtime directory.
const NAME: &str = "fastsapp";
/// What MultiZap answers a request it takes: `fastsapp:ok` on the wire.
const OK: &str = "ok";
/// Asks the running copy for its process id, which it answers with and
/// queues nothing: see [`Prelude::ProcessId`].
const PID: &str = "pid";
/// The longest activation token passed on. Startup ids and xdg-activation
/// tokens are far shorter.
const TOKEN_LIMIT: usize = 512;

pub enum Outcome {
    /// This process owns the instance guard.
    Only(Guard),
    /// Another instance is running and received the request.
    Surfaced,
    /// Another instance is running but could not take the request (an older
    /// copy that does not know the verb), so it was asked to show its window
    /// instead.
    Outdated,
    /// Another instance holds the lock but did not answer.
    Unanswered,
}

/// Request from another launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlCommand {
    /// Shows or creates the window.
    Show,
    /// Reload local theme files without opening the window.
    ReloadThemes,
    /// Quits, as the tray's Quit does: from the launcher's Quit action.
    Quit,
    /// Confirms an instance is running and changes nothing.
    Ping,
    /// Opens the chat a link named, showing the window as it does.
    OpenChat(crate::target::Request),
    /// Opens the invite dialog for the group a link named.
    OpenInvite(String),
    /// The activation token the launcher gave a later launch, for the window
    /// that launch is about to ask for: sent just before its request.
    Activation(crate::notify::ActivationToken),
}

type Queue = Arc<Mutex<Vec<ControlCommand>>>;

/// Marks this process as the running instance until it exits.
pub struct Guard {
    /// Requests queued by later launches.
    commands: Queue,
    /// Held until the process exits.
    _claim: fastframe_instance::Guard,
    /// The linked accounts' lock, held until the process exits.
    _session: Option<std::fs::File>,
}

impl Guard {
    /// Shared request queue drained by the app.
    pub fn commands(&self) -> Queue {
        Arc::clone(&self.commands)
    }
}

/// MultiZap's slot: its runtime directory, with the prefix older copies use.
fn slot(dir: &Path) -> fastframe_instance::Slot {
    fastframe_instance::Slot::at(dir, NAME)
}

/// Becomes the running instance, or hands `verb` to the one already running.
///
/// Whatever the running copy makes of `verb`, a launch that finds one never
/// runs beside it on the same archive and linked device: a copy too old to
/// know the verb is asked to show its window instead.
///
/// fastframe-instance runs unguarded when it cannot serve its channel (a
/// socket path too long, a directory it cannot write), and lets its lock go
/// so later launches do not wait for an answer that never comes. A second
/// lock beside the linked accounts (`AppDirs::session_lock_file`) keeps such
/// a launch from opening the same sessions: it stops as unanswered.
pub fn acquire(dirs: &crate::paths::AppDirs, waker: &crate::backend::Waker, verb: &str) -> Outcome {
    // A hidden start only asks whether a copy runs and brings nothing forward.
    let prelude = (verb != "ping").then(Prelude::for_this_launch).flatten();
    acquire_with(dirs, waker, verb, prelude)
}

/// [`acquire`], with what is handed over before `verb` given.
fn acquire_with(
    dirs: &crate::paths::AppDirs,
    waker: &crate::backend::Waker,
    verb: &str,
    prelude: Option<Prelude>,
) -> Outcome {
    let dir = dirs.runtime.as_path();
    let commands = Queue::default();
    // The prelude goes first, through the same claim, so a launch that finds
    // no copy running becomes it at once and pays no extra request.
    let first = match prelude {
        None => claim(dir, verb, &commands, waker),
        Some(prelude) => match claim(dir, &prelude.request(), &commands, waker) {
            fastframe_instance::Claim::Running(reply) => {
                prelude.answered(&reply);
                match send(dir, verb) {
                    Sent::Taken => return Outcome::Surfaced,
                    Sent::Older => {
                        return fall_back(verb, || matches!(send(dir, "show"), Sent::Taken));
                    }
                    // It ended between the two requests: start as the next.
                    Sent::NotRunning => claim(dir, verb, &commands, waker),
                    Sent::Failed(_) => return Outcome::Unanswered,
                }
            }
            first @ fastframe_instance::Claim::First(_) => first,
            // A copy from before the prelude declines it (or, from before
            // declining, says nothing): it gets the request as before.
            _ => claim(dir, verb, &commands, waker),
        },
    };
    let claim = match first {
        fastframe_instance::Claim::First(claim) => claim,
        fastframe_instance::Claim::Running(_) => return Outcome::Surfaced,
        // The copy declined the verb, or ignored it as copies from before
        // `fastframe-instance` ignore what they do not know (or answered in
        // a way this build does not know): it holds the slot either way, so
        // it is at most brought forward.
        _ => {
            return fall_back(verb, || matches!(send(dir, "show"), Sent::Taken));
        }
    };
    let session = match lock_session(dirs) {
        Ok(Some(session)) => Some(session),
        Ok(None) => {
            log::warn!("another MultiZap holds the linked accounts but did not answer");
            return Outcome::Unanswered;
        }
        Err(error) => {
            log::warn!("cannot take the linked accounts' lock: {error}");
            None
        }
    };
    Outcome::Only(Guard {
        commands,
        _claim: claim,
        _session: session,
    })
}

/// Takes the linked accounts' lock, or returns `None` while another process
/// holds it. The operating system lets it go when the process ends.
fn lock_session(dirs: &crate::paths::AppDirs) -> std::io::Result<Option<std::fs::File>> {
    crate::paths::create_private(&dirs.state)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(dirs.session_lock_file())?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

/// What a launch reports when the copy holding the slot did not take `verb`.
/// A request beyond showing the window is retried as `show`, which every
/// copy answers; `show` and `ping` themselves are not, as their answer is
/// already the one being waited for.
fn fall_back(verb: &str, show: impl FnOnce() -> bool) -> Outcome {
    if matches!(verb, "show" | "ping") {
        return Outcome::Unanswered;
    }
    // One more try, without waiting for a copy that may still be starting:
    // the first request already waited for it.
    if show() {
        Outcome::Outdated
    } else {
        Outcome::Unanswered
    }
}

/// Takes the slot, queueing what later launches ask for, or hands `verb` to
/// the copy that holds it.
fn claim(
    dir: &Path,
    verb: &str,
    commands: &Queue,
    waker: &crate::backend::Waker,
) -> fastframe_instance::Claim {
    let (commands, waker) = (Arc::clone(commands), waker.clone());
    slot(dir).claim(verb, move |request| {
        if request == PID {
            return Some(std::process::id().to_string());
        }
        let command = parse(request)?;
        commands
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(command);
        waker.wake();
        Some(OK.to_owned())
    })
}

/// What a launch hands the running copy just before a request that brings
/// its window forward. Desktops give the focus to what the person just
/// started, which is this launch, not to a copy running in the background,
/// so the window that copy shows would open behind the one in use, or only
/// flash on the taskbar. A copy from before the prelude declines it, and
/// the request goes on as before.
#[derive(Debug, PartialEq, Eq)]
enum Prelude {
    /// Windows: asks the running copy's process id and lets that process
    /// take the foreground (`AllowSetForegroundWindow`), which this launch
    /// may do as the process the person started, until their next input.
    ProcessId,
    /// Linux: the activation token the launcher gave this launch
    /// (xdg-activation on Wayland, a startup id on X11), for the window the
    /// running copy shows: the compositor focuses a window made with it, and
    /// the launcher's busy cursor ends once that window is up.
    Activation(String),
}

impl Prelude {
    /// This platform's prelude for this launch, if it has one. macOS has
    /// none: opening the app again from the Finder or the Dock starts no
    /// second copy, the system activates the running one, and a launch from
    /// a terminal is not the active app, so it has no activation to give.
    fn for_this_launch() -> Option<Self> {
        if cfg!(windows) {
            Some(Self::ProcessId)
        } else if cfg!(target_os = "linux") {
            launch_token().map(Self::Activation)
        } else {
            None
        }
    }

    /// The request that carries it.
    fn request(&self) -> String {
        match self {
            Self::ProcessId => PID.to_owned(),
            Self::Activation(token) => format!("activation {token}"),
        }
    }

    /// Acts on the running copy's reply.
    fn answered(&self, reply: &str) {
        match self {
            Self::ProcessId => {
                if let Some(pid) = running_pid(reply) {
                    allow_foreground(pid);
                }
            }
            Self::Activation(_) => {}
        }
    }
}

/// The running copy's process id in its reply to [`PID`], unless it is this
/// process (a test holding both ends) or not one at all.
fn running_pid(reply: &str) -> Option<u32> {
    reply
        .parse::<u32>()
        .ok()
        .filter(|&pid| pid != 0 && pid != std::process::id())
}

/// Lets `pid` take the foreground until the person's next input. Nothing to
/// do when Windows refuses: the window then opens as it did before.
fn allow_foreground(pid: u32) {
    #[cfg(windows)]
    {
        // SAFETY: takes a plain process id and touches no memory of ours.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid) };
    }
    #[cfg(not(windows))]
    let _ = pid;
}

/// The activation token the launcher put in this launch's environment, read
/// as the window it would have opened reads it.
fn launch_token() -> Option<String> {
    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|token| !token.is_empty())
        .filter(|token| is_activation_token(token))
}

/// Whether `token` may travel on the channel: one word of printable ASCII,
/// which every launcher's tokens are, and short.
fn is_activation_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= TOKEN_LIMIT
        && token.bytes().all(|byte| byte.is_ascii_graphic())
}

/// What became of a request [`send`] made of the running copy.
#[derive(Debug)]
pub enum Sent {
    /// The running copy took the request.
    Taken,
    /// No copy is running.
    NotRunning,
    /// A copy is running that does not know the request: it declines it
    /// or, before declining existed, closes without a word.
    Older,
    /// A copy holds the slot but could not be asked.
    Failed(std::io::Error),
}

/// Sends one request to the running copy, without becoming it when there is
/// none: for a command-line action that only makes sense while MultiZap runs.
pub fn send(dir: &Path, verb: &str) -> Sent {
    sent(slot(dir).send(verb).map(drop))
}

/// Reads the result of a request.
fn sent(result: std::io::Result<()>) -> Sent {
    use std::io::ErrorKind;
    match result {
        Ok(()) => Sent::Taken,
        Err(error) => match error.kind() {
            ErrorKind::NotFound | ErrorKind::ConnectionRefused => Sent::NotRunning,
            // Only MultiZap listens in the slot, so a refusal or a silent
            // close comes from a copy older than the request.
            ErrorKind::PermissionDenied | ErrorKind::InvalidData | ErrorKind::UnexpectedEof => {
                Sent::Older
            }
            _ => Sent::Failed(error),
        },
    }
}

/// The verbs another launch may send. Anything else is declined.
///
/// `open` carries the whole request, so it is read and held to the same rule
/// [`crate::target::parse`] applies rather than being trusted as it arrives.
fn parse(verb: &str) -> Option<ControlCommand> {
    if let Some(request) = verb.strip_prefix("open ") {
        return crate::target::Request::from_verb(request).map(ControlCommand::OpenChat);
    }
    if let Some(token) = verb.strip_prefix("activation ") {
        return is_activation_token(token).then(|| {
            ControlCommand::Activation(crate::notify::ActivationToken::new(token.to_owned()))
        });
    }
    if let Some(code) = verb.strip_prefix("invite ") {
        // Held to the rule a clicked link meets, not trusted as it arrives.
        let url = format!("https://chat.whatsapp.com/{code}");
        return crate::safety::group_invite_code(&url).map(ControlCommand::OpenInvite);
    }
    match verb {
        "show" => Some(ControlCommand::Show),
        "reload-themes" => Some(ControlCommand::ReloadThemes),
        "quit" => Some(ControlCommand::Quit),
        "ping" => Some(ControlCommand::Ping),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn only_our_own_verbs_are_understood() {
        assert_eq!(parse("show"), Some(ControlCommand::Show));
        assert_eq!(parse("ping"), Some(ControlCommand::Ping));
        assert_eq!(parse("reload-themes"), Some(ControlCommand::ReloadThemes));
        assert_eq!(
            parse("open 20123456789@s.whatsapp.net"),
            Some(ControlCommand::OpenChat(crate::target::Request {
                chat: "20123456789@s.whatsapp.net".into(),
                text: None
            }))
        );
        assert_eq!(
            parse("open 20123456789@s.whatsapp.net\tHello%20there"),
            Some(ControlCommand::OpenChat(crate::target::Request {
                chat: "20123456789@s.whatsapp.net".into(),
                text: Some("Hello there".into())
            }))
        );
        assert_eq!(
            parse("invite AbCdEf1234567890XyZ"),
            Some(ControlCommand::OpenInvite("AbCdEf1234567890XyZ".into()))
        );
        assert_eq!(parse("invite ../evil"), None);
        assert_eq!(parse("invite short"), None);
        // A chat this copy would not have opened is declined, not acted on.
        assert_eq!(parse("open 20123456789@lid"), None);
        assert_eq!(parse("open"), None);
        assert_eq!(parse("quit"), Some(ControlCommand::Quit));
        assert_eq!(
            parse("activation cinnamon-launcher-1234-host-multizap-0_TIME5678"),
            Some(ControlCommand::Activation(
                crate::notify::ActivationToken::new(
                    "cinnamon-launcher-1234-host-multizap-0_TIME5678".into()
                )
            ))
        );
        // One word of printable ASCII, and short, or nothing.
        assert_eq!(parse("activation "), None);
        assert_eq!(parse("activation two words"), None);
        assert_eq!(parse("activation caf\u{e9}"), None);
        assert!(parse(&format!("activation {}", "a".repeat(TOKEN_LIMIT))).is_some());
        assert_eq!(
            parse(&format!("activation {}", "a".repeat(TOKEN_LIMIT + 1))),
            None
        );
        // Answered by the channel itself, never queued.
        assert_eq!(parse(PID), None);
        assert_eq!(parse("GET / HTTP/1.1"), None);
        assert_eq!(parse("frobnicate"), None);
        assert_eq!(parse(""), None);
    }

    const INVITE: &str = "invite AbCdEf1234567890XyZ";

    /// What a copy holding the slot was asked for.
    type Seen = Arc<Mutex<Vec<String>>>;

    /// A copy from before `invite` declines it. The launch must not start
    /// beside it, so the copy is asked to show its window instead.
    #[test]
    fn a_copy_that_declines_the_verb_is_brought_forward() {
        let home = tempfile::tempdir().unwrap();
        let dirs = crate::paths::AppDirs::under(home.path());
        let dir = dirs.runtime.clone();
        let seen = Seen::default();
        let record = Arc::clone(&seen);
        let fastframe_instance::Claim::First(older) = slot(&dir).claim("show", move |request| {
            record.lock().unwrap().push(request.to_owned());
            (request == "show").then(|| OK.to_owned())
        }) else {
            panic!("the older copy takes the slot");
        };
        let outcome = acquire_with(&dirs, &crate::backend::Waker::default(), INVITE, None);
        assert!(matches!(outcome, Outcome::Outdated));
        assert_eq!(
            *seen.lock().unwrap(),
            vec![INVITE.to_owned(), "show".to_owned()]
        );
        drop(older);
    }

    /// A launch that brings the window forward first asks the running copy
    /// for its process id, which it answers without queueing anything, then
    /// hands over its request.
    #[test]
    fn the_running_copy_names_its_process_before_the_request() {
        let home = tempfile::tempdir().unwrap();
        let dirs = crate::paths::AppDirs::under(home.path());
        let waker = crate::backend::Waker::default();
        let Outcome::Only(first) = acquire_with(&dirs, &waker, "show", Some(Prelude::ProcessId))
        else {
            panic!("with no copy running, the prelude's claim makes this one it");
        };
        assert_eq!(
            slot(&dirs.runtime).send(PID).unwrap(),
            std::process::id().to_string()
        );
        assert!(
            first.commands().lock().unwrap().is_empty(),
            "nothing queued"
        );

        assert!(matches!(
            acquire_with(&dirs, &waker, "show", Some(Prelude::ProcessId)),
            Outcome::Surfaced
        ));
        assert!(matches!(
            acquire_with(&dirs, &waker, INVITE, Some(Prelude::ProcessId)),
            Outcome::Surfaced
        ));
        assert_eq!(
            *first.commands().lock().unwrap(),
            vec![
                ControlCommand::Show,
                ControlCommand::OpenInvite("AbCdEf1234567890XyZ".into())
            ]
        );
    }

    /// The launcher's activation token reaches the running copy just before
    /// the request whose window it is for.
    #[test]
    fn the_launch_token_goes_just_before_the_request() {
        let home = tempfile::tempdir().unwrap();
        let dirs = crate::paths::AppDirs::under(home.path());
        let waker = crate::backend::Waker::default();
        let Outcome::Only(first) = acquire_with(&dirs, &waker, "ping", None) else {
            panic!("the first launch takes the slot");
        };
        let token = "gnome-shell/MultiZap/4321-1-host_TIME99";
        let outcome = acquire_with(
            &dirs,
            &waker,
            "show",
            Some(Prelude::Activation(token.to_owned())),
        );
        assert!(matches!(outcome, Outcome::Surfaced));
        assert_eq!(
            *first.commands().lock().unwrap(),
            vec![
                ControlCommand::Activation(crate::notify::ActivationToken::new(token.to_owned())),
                ControlCommand::Show,
            ]
        );
    }

    /// A copy from before the prelude declines it and gets the request as
    /// before; one too old for the request too is brought forward.
    #[test]
    fn a_copy_that_declines_the_prelude_gets_the_request_as_before() {
        let home = tempfile::tempdir().unwrap();
        let dirs = crate::paths::AppDirs::under(home.path());
        let seen = Seen::default();
        let record = Arc::clone(&seen);
        let fastframe_instance::Claim::First(older) =
            slot(&dirs.runtime).claim("show", move |request| {
                record.lock().unwrap().push(request.to_owned());
                matches!(request, "show" | "ping").then(|| OK.to_owned())
            })
        else {
            panic!("the older copy takes the slot");
        };
        let waker = crate::backend::Waker::default();
        assert!(matches!(
            acquire_with(&dirs, &waker, "show", Some(Prelude::ProcessId)),
            Outcome::Surfaced
        ));
        let activation = Prelude::Activation("token".to_owned());
        assert!(matches!(
            acquire_with(&dirs, &waker, INVITE, Some(activation)),
            Outcome::Outdated
        ));
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                PID.to_owned(),
                "show".to_owned(),
                "activation token".to_owned(),
                INVITE.to_owned(),
                "show".to_owned(),
            ]
        );
        drop(older);
    }

    /// Only another process is let take the foreground.
    #[test]
    fn only_another_process_is_named() {
        let other = std::process::id().wrapping_add(1).max(1);
        assert_eq!(running_pid(&other.to_string()), Some(other));
        assert_eq!(running_pid(&std::process::id().to_string()), None);
        assert_eq!(running_pid("0"), None);
        assert_eq!(running_pid("ok"), None);
        assert_eq!(running_pid("-1"), None);
        assert_eq!(running_pid(""), None);
    }

    /// A hidden start hands nothing over before its `ping`.
    #[test]
    fn a_hidden_start_brings_nothing_forward() {
        let home = tempfile::tempdir().unwrap();
        let dirs = crate::paths::AppDirs::under(home.path());
        let seen = Seen::default();
        let record = Arc::clone(&seen);
        let fastframe_instance::Claim::First(running) =
            slot(&dirs.runtime).claim("show", move |request| {
                record.lock().unwrap().push(request.to_owned());
                Some(OK.to_owned())
            })
        else {
            panic!("the running copy takes the slot");
        };
        assert!(matches!(
            acquire(&dirs, &crate::backend::Waker::default(), "ping"),
            Outcome::Surfaced
        ));
        assert_eq!(*seen.lock().unwrap(), vec!["ping".to_owned()]);
        drop(running);
    }

    /// A copy that closes the connection on a verb it does not know, without
    /// a reply, is still running: it is asked to show its window too.
    #[cfg(unix)]
    #[test]
    fn a_copy_that_ignores_the_verb_is_brought_forward() {
        use std::io::BufRead;
        let home = tempfile::tempdir().unwrap();
        let dirs = crate::paths::AppDirs::under(home.path());
        let dir = dirs.runtime.clone();
        std::fs::create_dir_all(&dir).unwrap();
        let lock = std::fs::File::create(dir.join("instance.lock")).unwrap();
        lock.try_lock().expect("the older copy's lock");
        let listener = std::os::unix::net::UnixListener::bind(dir.join("instance.sock")).unwrap();
        let seen = Seen::default();
        let record = Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                let mut reader = std::io::BufReader::new(&stream);
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let line = line.trim_end().to_owned();
                if line == "fastsapp:show" {
                    let _ = (&stream).write_all(b"fastsapp:ok\n");
                }
                record.lock().unwrap().push(line);
            }
        });
        let outcome = acquire_with(&dirs, &crate::backend::Waker::default(), INVITE, None);
        assert!(matches!(outcome, Outcome::Outdated));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.last().map(String::as_str), Some("fastsapp:show"));
        assert!(
            seen.iter()
                .any(|line| line == &format!("fastsapp:{INVITE}"))
        );
        drop(lock);
    }

    /// Showing the window is the fallback, so a copy that does not take
    /// `show` or `ping` is not asked again, and one that answers nothing at
    /// all is reported as before.
    #[test]
    fn only_requests_beyond_the_window_fall_back_to_showing_it() {
        let never = || -> bool { panic!("not asked again") };
        assert!(matches!(fall_back("show", never), Outcome::Unanswered));
        assert!(matches!(fall_back("ping", never), Outcome::Unanswered));
        assert!(matches!(fall_back(INVITE, || true), Outcome::Outdated));
        assert!(matches!(fall_back(INVITE, || false), Outcome::Unanswered));
        assert!(matches!(
            fall_back("open 20123456789@s.whatsapp.net", || true),
            Outcome::Outdated
        ));
    }

    #[cfg(not(unix))]
    fn connect(port: u16) -> std::net::TcpStream {
        std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).expect("a connection")
    }

    /// Sends `line` the way a copy from before fastframe-instance does, with
    /// `token` first on Windows, and returns the raw reply.
    fn raw_request(dir: &Path, line: &str, token: Option<&str>) -> String {
        #[cfg(unix)]
        let mut stream = {
            let _ = token;
            std::os::unix::net::UnixStream::connect(dir.join("instance.sock")).unwrap()
        };
        #[cfg(not(unix))]
        let mut stream = {
            let key = std::fs::read_to_string(dir.join("instance.key")).unwrap();
            let mut key = key.lines();
            let port: u16 = key.next().unwrap().parse().unwrap();
            let written = key.next().unwrap().to_owned();
            let mut stream = connect(port);
            let token = token.map_or(written, str::to_owned);
            stream.write_all(format!("{token}\n").as_bytes()).unwrap();
            stream
        };
        stream.write_all(format!("{line}\n").as_bytes()).unwrap();
        let mut reply = String::new();
        let _ = stream.read_to_string(&mut reply);
        reply
    }

    /// A second launch reaches the first, whether it is this version or one
    /// from before fastframe-instance, which writes and expects the same
    /// lines: `fastsapp:show` in, `fastsapp:ok` out. Themes reload without a
    /// window. Unknown verbs are declined, and on Windows a wrong token gets
    /// no reply.
    #[test]
    fn a_second_launch_reaches_the_queue_on_the_old_wire() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("runtime");
        let waker = crate::backend::Waker::default();
        let commands = Queue::default();
        let fastframe_instance::Claim::First(first) = claim(&dir, "show", &commands, &waker) else {
            panic!("the first launch takes the slot");
        };

        // A launch of this version.
        let second = claim(&dir, "show", &Queue::default(), &waker);
        assert!(matches!(second, fastframe_instance::Claim::Running(reply) if reply == OK));
        assert!(matches!(send(&dir, "reload-themes"), Sent::Taken));
        assert!(matches!(send(&dir, "quit"), Sent::Taken));
        assert!(
            matches!(send(&dir, "frobnicate"), Sent::Older),
            "a verb this copy does not know is declined"
        );
        assert!(matches!(
            claim(&dir, "frobnicate", &Queue::default(), &waker),
            fastframe_instance::Claim::Declined
        ));

        // A launch of an older version.
        assert_eq!(raw_request(&dir, "fastsapp:show", None), "fastsapp:ok\n");
        assert_eq!(
            raw_request(&dir, "fastsapp:frobnicate", None),
            "fastsapp!declined\n",
            "which an older copy reads as no answer"
        );
        #[cfg(not(unix))]
        assert_eq!(
            raw_request(&dir, "fastsapp:show", Some(&"0".repeat(64))),
            "",
            "a wrong token is refused"
        );

        assert_eq!(
            *commands.lock().unwrap(),
            vec![
                ControlCommand::Show,
                ControlCommand::ReloadThemes,
                ControlCommand::Quit,
                ControlCommand::Show,
            ]
        );
        drop(first);
    }

    /// `multizap quit` against a copy from before the verb: one that declines
    /// it is left running and reported as older, and nothing new starts.
    #[test]
    fn a_copy_that_declines_quit_is_reported_as_older() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("runtime");
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        // The handler of a copy that knows only `show` and `ping`.
        let fastframe_instance::Claim::First(older) = slot(&dir).claim("show", move |request| {
            seen.lock().unwrap().push(request.to_owned());
            matches!(request, "show" | "ping").then(|| OK.to_owned())
        }) else {
            panic!("the older copy takes the slot");
        };
        assert!(matches!(send(&dir, "quit"), Sent::Older));
        assert_eq!(*asked.lock().unwrap(), vec!["quit".to_owned()]);
        drop(older);
    }

    /// Copies from before declining existed close the connection without a
    /// word when they do not know a verb.
    #[cfg(unix)]
    #[test]
    fn a_copy_that_ignores_quit_is_reported_as_older() {
        let home = tempfile::tempdir().unwrap();
        let socket = home.path().join("instance.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let older = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = [0u8; 64];
            let _ = stream.read(&mut line);
        });
        assert!(matches!(send(home.path(), "quit"), Sent::Older));
        older.join().unwrap();
    }

    /// A copy whose channel cannot be reached (fastframe-instance runs
    /// unguarded and lets its lock go when it cannot listen) still holds the
    /// linked accounts: a second launch stops instead of opening the same
    /// sessions, and starts once that copy has ended.
    #[test]
    fn a_copy_without_a_channel_still_keeps_a_second_one_off_its_sessions() {
        let home = tempfile::tempdir().unwrap();
        let dirs = crate::paths::AppDirs::under(home.path());
        let waker = crate::backend::Waker::default();
        let Outcome::Only(first) = acquire(&dirs, &waker, "show") else {
            panic!("the first launch takes the slot");
        };
        // A slot the second launch takes for itself, as it does when the
        // first could not listen and let its lock go.
        let unreachable = crate::paths::AppDirs {
            runtime: home.path().join("elsewhere"),
            ..dirs.clone()
        };
        assert!(matches!(
            acquire(&unreachable, &waker, "show"),
            Outcome::Unanswered
        ));
        drop(first);
        assert!(matches!(
            acquire(&unreachable, &waker, "show"),
            Outcome::Only(_)
        ));
    }

    /// No copy in the slot means none runs: MultiZap asks no fixed port,
    /// where a ZapFast running beside it would answer for it. Anything else
    /// that goes wrong is reported, never read as permission to start.
    #[test]
    fn a_request_reads_who_answered() {
        use std::io::{Error, ErrorKind};
        assert!(matches!(sent(Ok(())), Sent::Taken));
        assert!(matches!(
            sent(Err(Error::from(ErrorKind::NotFound))),
            Sent::NotRunning
        ));
        assert!(matches!(
            sent(Err(ErrorKind::ConnectionRefused.into())),
            Sent::NotRunning
        ));
        assert!(matches!(
            sent(Err(ErrorKind::PermissionDenied.into())),
            Sent::Older
        ));
        assert!(matches!(
            sent(Err(ErrorKind::TimedOut.into())),
            Sent::Failed(_)
        ));
    }
}
