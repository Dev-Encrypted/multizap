//! `multizap mcp` as an MCP client sees it: the built executable, spoken to
//! over stdin and stdout, in front of a stand-in for the running app.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

/// The relay, with a line reader on its stdout.
struct Relay {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl Relay {
    fn start(arguments: &[&str], token: Option<&str>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_multizap"));
        command
            .arg("mcp")
            .args(arguments)
            .env_remove("RUST_LOG")
            .env_remove("MULTIZAP_MCP_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(token) = token {
            command.env("MULTIZAP_MCP_TOKEN", token);
        }
        let mut child = command.spawn().expect("the multizap executable runs");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut relay = Self {
            child,
            stdin,
            lines,
        };
        let initialized = relay.request(
            1,
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "relay-test", "version": "1.0"}
            }),
        );
        assert_eq!(initialized["result"]["serverInfo"]["name"], "multizap");
        relay.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        relay
    }

    fn send(&mut self, message: Value) {
        writeln!(self.stdin, "{message}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let line = self
                .lines
                .recv_timeout(Duration::from_secs(40))
                .expect("the relay answers");
            let message: Value = serde_json::from_str(&line).expect("stdout carries only JSON");
            if message["id"] == json!(id) {
                return message;
            }
        }
    }

    fn call(&mut self, id: u64, tool: &str, arguments: Value) -> Value {
        let answer = self.request(
            id,
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
        );
        answer["result"].clone()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The error code in a tool's failed result.
fn error_code(result: &Value) -> String {
    assert_eq!(result["isError"], json!(true), "{result}");
    let text = result["content"][0]["text"].as_str().expect("text");
    let error: Value = serde_json::from_str(text).unwrap();
    error["code"].as_str().unwrap().to_owned()
}

#[test]
fn without_a_token_every_tool_says_so() {
    let mut relay = Relay::start(&[], None);
    let tools = relay.request(2, "tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "list_accounts",
            "list_chats",
            "get_chat",
            "read_messages",
            "search_messages",
            "write_draft"
        ]
    );
    let result = relay.call(3, "list_accounts", json!({}));
    assert_eq!(error_code(&result), "token_missing");
    // A tool that does not exist is refused like bad arguments.
    let result = relay.call(4, "send_message", json!({"chat": "c_x", "text": "hi"}));
    assert_eq!(error_code(&result), "invalid_params");
}

/// What a client sends never reaches stderr, not even when the relay cannot
/// make sense of it: the SDK's error quotes the message it got, and the
/// relay used to print that error whole.
#[test]
fn stderr_never_quotes_the_client() {
    let marker = "private-marker-7f3a";
    let mut child = Command::new(env!("CARGO_BIN_EXE_multizap"))
        .arg("mcp")
        .env_remove("RUST_LOG")
        .env_remove("MULTIZAP_MCP_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the multizap executable runs");
    let mut stdin = child.stdin.take().unwrap();
    // A response where the SDK expects `initialize`.
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc": "2.0", "id": 1, "result": {"note": marker}})
    )
    .unwrap();
    drop(stdin);
    let mut stderr = child.stderr.take().unwrap();
    let reading = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stderr, &mut text);
        text
    });
    let mut exited = None;
    for _ in 0..200 {
        exited = child.try_wait().unwrap();
        if exited.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if exited.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let stderr = reading.join().unwrap();
    assert!(exited.is_some_and(|status| !status.success()), "{stderr}");
    assert!(stderr.contains("did not start an MCP session"), "{stderr}");
    assert!(!stderr.contains(marker), "{stderr}");
}

#[cfg(feature = "demo")]
mod against_a_stand_in {
    use super::*;
    use multizap::mcp::channel::Channel;
    use multizap::mcp::policy;
    use multizap::mcp::protocol::{Call, Outcome, Reply};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Answers every request as the app would answer `list_accounts`, and
    /// remembers what it was asked, on which connection.
    fn stand_in(
        channel: Arc<Channel>,
        stop: Arc<AtomicBool>,
    ) -> std::thread::JoinHandle<Vec<(u64, Call)>> {
        std::thread::spawn(move || {
            let mut asked = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                for incoming in channel.take() {
                    assert_eq!(incoming.client, "relay-test");
                    channel.reply(
                        incoming.connection,
                        &Reply {
                            id: incoming.request.id,
                            outcome: Outcome::Ok(json!({"accounts": []})),
                        },
                    );
                    asked.push((incoming.connection, incoming.request.call));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            asked
        })
    }

    #[test]
    fn a_call_reaches_the_app_and_its_answer_the_client() {
        let run = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel =
            Arc::new(Channel::start(run.path(), policy::verifier(&token), true, || {}).unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let answering = stand_in(Arc::clone(&channel), Arc::clone(&stop));
        let runtime = run.path().to_str().unwrap();
        let mut relay = Relay::start(&["--runtime", runtime], Some(&token));
        let result = relay.call(2, "list_accounts", json!({}));
        assert_eq!(result["isError"], json!(false), "{result}");
        assert_eq!(result["structuredContent"], json!({"accounts": []}));
        let result = relay.call(3, "list_chats", json!({"unread_only": true}));
        assert_eq!(result["isError"], json!(false), "{result}");
        assert_eq!(channel.status().clients.len(), 1);
        stop.store(true, Ordering::Relaxed);
        let asked = answering.join().unwrap();
        assert_eq!(asked.len(), 2);
        assert!(matches!(&asked[1].1, Call::ListChats(args) if args.unread_only));
    }

    /// A draft as long as the tool takes, in the escaping that makes it
    /// longest, reaches the app; arguments too long for the channel fail
    /// alone, and the connection carries the next call. The channel once
    /// took 64 KiB per request, and either call ended the connection.
    #[test]
    fn the_longest_draft_reaches_the_app_and_a_longer_call_fails_alone() {
        let run = tempfile::tempdir().unwrap();
        let token = policy::new_token();
        let channel =
            Arc::new(Channel::start(run.path(), policy::verifier(&token), true, || {}).unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let answering = stand_in(Arc::clone(&channel), Arc::clone(&stop));
        let runtime = run.path().to_str().unwrap();
        let mut relay = Relay::start(&["--runtime", runtime], Some(&token));
        let text = "\u{1}".repeat(65_536);
        let result = relay.call(2, "write_draft", json!({"chat": "c_x", "text": text}));
        assert_eq!(result["isError"], json!(false), "{result}");
        let result = relay.call(
            3,
            "write_draft",
            json!({"chat": "c".repeat(500_000), "text": "hi"}),
        );
        assert_eq!(error_code(&result), "invalid_params");
        let result = relay.call(4, "list_accounts", json!({}));
        assert_eq!(result["isError"], json!(false), "{result}");
        stop.store(true, Ordering::Relaxed);
        let asked = answering.join().unwrap();
        assert_eq!(asked.len(), 2);
        assert!(matches!(&asked[0].1, Call::WriteDraft(args) if args.text == text));
        assert_eq!(asked[0].0, asked[1].0, "the same connection");
    }

    #[test]
    fn a_wrong_token_is_refused_and_no_app_is_not_running() {
        let run = tempfile::tempdir().unwrap();
        let _channel = Channel::start(
            run.path(),
            policy::verifier(&policy::new_token()),
            true,
            || {},
        )
        .unwrap();
        let runtime = run.path().to_str().unwrap();
        let mut relay = Relay::start(&["--runtime", runtime], Some(&policy::new_token()));
        assert_eq!(
            error_code(&relay.call(2, "list_accounts", json!({}))),
            "refused"
        );

        let empty = tempfile::tempdir().unwrap();
        let runtime = empty.path().to_str().unwrap();
        let mut relay = Relay::start(&["--runtime", runtime], Some(&policy::new_token()));
        assert_eq!(
            error_code(&relay.call(2, "list_accounts", json!({}))),
            "not_running"
        );
    }
}
