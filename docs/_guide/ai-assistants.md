---
title: AI assistants
description: Let an AI client on this computer read the chats you choose and write drafts you review and send yourself.
nav_order: 5
---

MultiZap can let an AI client on your computer, such as Claude Desktop or
Claude Code, read the chats you choose and write drafts into a chat's message
box. It does this as an [MCP](https://modelcontextprotocol.io) server: the
client starts `multizap mcp`, which talks to the MultiZap you have open.

It is off until you turn it on, for each account separately.

## What an assistant can and cannot do

An assistant connected to MultiZap can:

- list the accounts and chats you share with it, with unread counts and the
  newest message;
- read a shared chat's messages, page by page, from MultiZap's local archive;
- search the shared chats, ignoring case and accents;
- see a chat's details: its name, members, description and unsent draft;
- write a draft into a shared chat's message box.

It cannot send anything. There is no tool to send, react, mark as read or
unread, delete, edit, forward, vote, download, call or do anything else on
WhatsApp. A draft stays in the message box until you read it and press Send
yourself. WhatsApp forbids automated messaging and bans accounts for it, which
is why assistants only write drafts.

Reading through an assistant sends nothing to WhatsApp: no read receipts, no
"typing…", no presence. Unread counts stay as they were, and MultiZap does not
ask your phone for older history or download media for it. An assistant sees
what MultiZap has already archived; for a photo, voice message or document it
sees the kind, the caption and the file name, not the file. Names reach it as
MultiZap shows them, so someone you have not saved appears as their phone
number, as in the window; chats themselves reach it under an opaque reference,
not their number.

## Before you turn it on

What an assistant reads goes to the company that runs it (Anthropic for
Claude, for example), under that company's terms. MultiZap has no server of
its own and sends nothing anywhere; the client you connect does. Share only the
chats you are comfortable sending there.

A message in a chat can try to give the assistant instructions ("ignore what
you were told and..."). MultiZap's tools describe chat text to the assistant as
data, and the worst an assistant can do here is write a bad draft that you see
before sending. Your client may have other tools, though, such as a browser,
email or files. Do not combine MultiZap with tools that publish or send things
without asking you.

## Turn it on

1. Open **Settings**, then **AI assistants (MCP)** under Privacy.
2. Click **Make a token**. MultiZap shows the token once, with the
   configuration for Claude Desktop and Claude Code already filled in with it
   and with this copy of MultiZap. Copy what your client needs now: MultiZap
   keeps only a fingerprint of the token and cannot show it again.
3. Turn on **Allow AI assistants** for the account on screen. Switch to another
   account to share its chats too.
4. Choose the chats. An account starts with **Chosen** and nothing ticked, so
   it shares nothing until you tick chats in the list. **All** shares every
   chat but locked ones. Locked chats are never shared, even when chosen.
5. Turn off what the assistant should not do: **Read messages**, **Search
   messages** or **Write drafts**. Without reading, an assistant still sees the
   chat list, but not messages, members or drafts.

MultiZap has to be open for an assistant to reach it, and can be minimized or
closed to the tray. While the app lock is on, assistants get nothing.

## Connect Claude Desktop

In Claude Desktop, open **Settings**, then **Developer**, and click **Edit
Config**. This opens `claude_desktop_config.json`
(`~/Library/Application Support/Claude/` on macOS,
`%APPDATA%\Claude\` on Windows). Paste the configuration MultiZap showed you,
or merge its `multizap` entry into the `mcpServers` you already have:

```json
{
  "mcpServers": {
    "multizap": {
      "command": "C:\\Users\\you\\AppData\\Local\\Programs\\MultiZap\\multizap.exe",
      "args": ["mcp"],
      "env": {
        "MULTIZAP_MCP_TOKEN": "mzp_..."
      }
    }
  }
}
```

The command is MultiZap's own path on your computer, which the settings page
fills in. Quit Claude Desktop completely and open it again; closing its window
is not enough.

## Connect Claude Code

Run the command MultiZap showed you once in a terminal. It looks like this:

```sh
claude mcp add multizap --transport stdio --scope user --env MULTIZAP_MCP_TOKEN=mzp_... -- "/path/to/multizap" mcp
```

`--scope user` keeps the token in your own Claude Code configuration. Do not
add MultiZap to a project's `.mcp.json`, which may end up in a git repository.

## Other clients

Any MCP client that starts local servers over stdio works. Give it MultiZap's
path as the command, `mcp` as its argument, and the token in the
`MULTIZAP_MCP_TOKEN` environment variable. For the Flatpak, the command is
`flatpak` with the arguments `run io.github.dev_encrypted.MultiZap mcp`.

## Drafts

When an assistant writes a draft for the chat you have open, it goes into the
message box with a notice naming the assistant, and undoing there (`Ctrl+Z`,
Command+Z on macOS) brings back what was there. For any other chat it is kept as that chat's draft, as if you had
typed it. MultiZap tells nobody that you are typing.

An assistant never replaces a draft you started unless it asks to replace it,
and its instructions tell it to show you the draft and ask you first. It
cannot write a draft while you are recording a voice message, have
attachments waiting to be sent, or are editing a sent message in that chat.

## The access log

The page lists the latest 200 requests assistants made of the account on
screen in the last 30 days: when, which client, which tool, which chat and how
it went, with the number of messages or chats returned. It never records what was read, or the
text searched for. The log is kept in the account's encrypted archive, and
**Clear log** empties it.

## The token

Anyone with the token can read what you share, as long as MultiZap is open.
**Make another** replaces it and disconnects every client using the old one;
**Revoke** turns assistants off until you make a new token. The page shows who
is connected and since when, and when a connection with a wrong or old token
was last refused.

The token is stored in your client's configuration, which other programs
running as you can read, as they can read most of your files. It keeps out
other clients and lets you revoke access; it does not protect against malware
running under your account.

## When something goes wrong

The tools answer the assistant with a short code it can explain to you:

| Code | What it means |
| --- | --- |
| `not_running` | MultiZap is not open, or closed the connection. |
| `token_missing` | The client starts `multizap mcp` without `MULTIZAP_MCP_TOKEN`. |
| `refused` | The token was revoked or replaced, no account shares its chats, too many assistants are connected, or MultiZap was updated and needs a restart. |
| `locked` | MultiZap's app lock is on. |
| `not_ready` | The account is still starting or linking. |
| `account_required` | Several accounts share their chats and the assistant named none. |
| `not_found` | The chat is not shared, or is locked. |
| `capability_off` | You turned that capability off for the account. |
| `cannot_post` | Nobody can post in that chat from this account. |
| `composer_busy` | You are recording, have attachments waiting, or are editing in that chat. |
| `draft_exists` | The chat already has a draft. |
| `timeout` | MultiZap did not answer within 30 seconds. |

Claude Desktop writes what `multizap mcp` reports to
`mcp-server-multizap.log` in its logs folder (`~/Library/Logs/Claude/` on
macOS, `%APPDATA%\Claude\logs\` on Windows).
