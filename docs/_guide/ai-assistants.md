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

- list the accounts and chats you share with it, with unread counts and, while
  reading is on, the newest message;
- read a shared chat's messages, page by page, from MultiZap's local archive;
- search the shared chats, ignoring case and accents. When an account could
  not finish its part (it took too long, was still opening, or its archive
  could not be read), the other accounts' results still come, marked as
  incomplete, so the assistant can tell you that some may be missing;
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
sees the kind, the caption and the file name, not the file. Very long text
reaches it cut, ending with a note of how much was left out.

## What it sees instead of phone numbers

No phone number reaches an assistant, and neither does a WhatsApp id. Chats
and messages reach it under opaque references that mean nothing outside
MultiZap, and names are replaced where MultiZap would show a number:

- Someone you have not saved appears as "Unnamed contact" and a short label,
  such as "Unnamed contact q4tz7kd2". The label stays the same for that person
  in that account, so the assistant can tell two of them apart without learning
  who they are. The same goes for senders, quoted authors, group members and
  mentions, including a mention MultiZap completed in your unsent text.
- Your chat with yourself appears as your profile name and "(You)", or just
  "You" when that name is your number.
- A contact card whose name is a number appears as "Contact".
- A group with no subject appears as "Group", never as the list of its members.
- An account with no name of yours or its profile appears as "Account" and its
  number here, such as "Account 1", never its phone number.
- Searching the chat list by name does not find a chat by its phone number.
- Searching messages matches the text the assistant reads, so a mention's
  number finds nothing, and neither does the number a contact card is named
  by: the assistant reads the person's name, or "Contact", there.

Numbers that someone typed inside a message are part of the conversation, and
MultiZap passes message text on as it is. If a chat has numbers you do not want
an assistant to see, do not share that chat.

A reply that quotes a message from a different chat, such as a private reply to
a message in a group, carries the quote only if that other chat is shared too,
and not locked. Otherwise nothing of the quote reaches the assistant, not even
who wrote it.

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
   chat list, but no messages, members, descriptions or drafts, and searching
   stops too, because a search hands back messages. **Search messages** is
   offered only while **Read messages** is on; its setting is kept for when you
   turn reading back on.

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

That command puts the token on a command line. It stays in your terminal's
history, and while the command runs, other programs running as you may see it
in the list of processes. To keep it out of both, do one of these:

- Delete that line from your shell's history afterwards.
- Start the command with a space, in a shell that skips such lines. Bash does
  when `HISTCONTROL` includes `ignorespace`.
- Better, skip the command line and write the token into the configuration
  file yourself. Claude Code keeps user-scope servers in `.claude.json` in your
  home folder (`~/.claude.json`, or `%USERPROFILE%\.claude.json` on Windows).
  With Claude Code closed, add this under the top-level `mcpServers` object,
  next to any servers already there:

  ```json
  "multizap": {
    "type": "stdio",
    "command": "/path/to/multizap",
    "args": ["mcp"],
    "env": {
      "MULTIZAP_MCP_TOKEN": "mzp_..."
    }
  }
  ```

`claude mcp add-json` takes the same JSON as an argument, so it leaves the
token in the history just as `claude mcp add` does.

Either way, the token ends up as plain text in a file your client reads. Keep
that file readable by you alone.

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

While a message box holds a draft exactly as the assistant wrote it, only a
key press or click you start after the draft appeared sends it. An Enter or a
click on Send already on its way, a key held down from before (in the box or
on the Send button), or a mouse button pressed before the draft appeared sends
nothing. The same holds when the draft comes back later: when you open its
chat, switch back to its account, or after a restart, in the message box of
either pane, and for files sent with the draft as their caption. Press Send
again once you have read the draft. Text you typed or edited yourself sends
as always.

Text an assistant wrote does not get an automatic link preview until you edit
it or click in the message box, so a link in it is not fetched before you have
seen it. MultiZap remembers where the text came from, also in a draft it has
stored for a closed chat, and when your phone clears that chat while the text
is still in the message box.

An assistant never replaces a draft you started unless it asks to replace it,
and its instructions tell it to show you the draft and ask you first. It
cannot write a draft while you are recording a voice message, have
attachments waiting to be sent, or are editing a sent message in that chat.

## The access log

The page lists the latest 200 requests assistants made of the account on
screen in the last 30 days: when, which client, which tool, which chat and how
it went, with the number of messages or chats returned. It never records what was read, or the
text searched for. The log is kept in the account's encrypted archive, and
**Clear log** empties it. Entries older than 30 days are dropped whenever the
log is read, and the page stops showing them even when left open for days.

## Unlinking an account

When you unlink an account, what it shared is forgotten. **Allow AI
assistants** goes back to off with no chats chosen, and the access log is
deleted with the archive. If you link a number there again, it shares nothing
until you turn it on again. This also holds whenever the account shows the QR
code or a pairing code to link, so a number linked after MultiZap was closed
in the middle of an unlink shares nothing either. A request still waiting when
the account was unlinked leaves no entry in the log.

The token belongs to the whole app, so it keeps working for your other
accounts. It gives no access to the unlinked account, or to a number linked
later, until you turn that account on.

A request that was still waiting for the archive when you changed something is
answered under what holds at that moment. If you lock MultiZap, turn reading
off, take a chat off the list, lock the chat or unlink the account while a
read or search is under way, the assistant gets an error, or a search leaves
out what no longer applies. An answer MultiZap had already finished before the
change may still reach the assistant, along with any others it finished for
that client and has not sent yet.

Turning off **Allow AI assistants** for the last account that had it on
disconnects every client at once, and answers not sent yet are dropped. Until
an account is turned on again, assistants get `refused`.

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
| `account_not_found` | The account does not share its chats, or was unlinked while the request waited. |
| `not_found` | The chat is not shared, is locked, or stopped being shared while the request waited. |
| `capability_off` | You turned that capability off for the account. Searching also needs reading on. |
| `invalid_params` | An argument is out of range, or the page the assistant asked to continue from no longer exists in that chat. |
| `cannot_post` | Nobody can post in that chat from this account. |
| `composer_busy` | You are recording, have attachments waiting, or are editing in that chat. |
| `draft_exists` | The chat already has a draft. |
| `draft_not_saved` | MultiZap could not store the draft, so it took it back out of the message box, unless you had already changed it. |
| `draft_outcome_unknown` | MultiZap did not confirm in time that it stored the draft. It may be there or not; the assistant should look before writing again. |
| `timeout` | MultiZap did not answer within 30 seconds, or a search ran too long and was stopped. Narrow it to a chat or a few days. |

Claude Desktop writes what `multizap mcp` reports to
`mcp-server-multizap.log` in its logs folder (`~/Library/Logs/Claude/` on
macOS, `%APPDATA%\Claude\logs\` on Windows).
