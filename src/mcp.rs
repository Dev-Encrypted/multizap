//! The read-and-draft MCP server (`docs/specs/mcp.md`).
//!
//! An AI client the person connects launches `multizap mcp` ([`relay`]),
//! which speaks the Model Context Protocol on stdin and stdout and hands
//! each tool call to the running app over a private channel of its own
//! ([`channel`]). The app decides everything there: whether the app
//! lock is on, which accounts, chats and capabilities the person shared
//! ([`policy`]), and what each tool may see. It reads the local archive and
//! writes drafts into a chat's composer, and nothing else: no tool sends,
//! reacts, marks read or does anything else on WhatsApp.

pub mod channel;
pub mod policy;
pub mod protocol;
pub mod relay;
pub mod search;

/// The environment variable `multizap mcp` reads the access token from. A
/// command-line argument would show in the list of processes.
pub const TOKEN_VARIABLE: &str = "MULTIZAP_MCP_TOKEN";
