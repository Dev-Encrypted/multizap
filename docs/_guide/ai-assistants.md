---
title: AI assistants
description: Summarize a chat, get a suggested reply, find open questions or translate a message with the AI provider you choose, or let an AI client on this computer read the chats you choose and write drafts you review and send yourself.
nav_order: 5
---

MultiZap works with AI in two ways, both off until you turn them on, for each
account separately:

- The [built-in AI](#built-in-ai) asks the AI provider you choose, with your
  own key, for a summary of a chat, a suggested reply, the questions waiting
  for your answer or the translation of a message.
- An [AI client on this computer](#ai-clients-on-this-computer), such as
  Claude Desktop or Claude Code, can read the chats you choose and write
  drafts into a chat's message box.

Neither sends anything to WhatsApp: you read what they write and send it
yourself.

## Built-in AI

Open **Settings > AI assistants**. Under **Built-in AI**:

1. Choose the **Provider**: **Anthropic**, **OpenAI-compatible** (OpenAI,
   OpenRouter, Groq, or a model running on this computer such as Ollama or LM
   Studio) or **Google Gemini**.
2. Check the **Model**. Anthropic starts with Claude Opus 5.5
   (`claude-opus-5-5`); for the other two, write the model's name as your
   provider gives it. For an OpenAI-compatible provider, also set the
   **Address**: it must start with `https://`, except for a server on this
   computer, such as `http://localhost:11434/v1` for Ollama.
3. Paste your **API key** and click **Save**. The key is kept in your
   system's keyring, never in MultiZap's files, and is not shown again.
   **Delete** removes it. A server on this computer may need no key. An
   OpenAI-compatible key goes only to the address it was saved for: after
   you change the **Address**, it is not sent, and Settings says so until
   you delete it and save one for the new address.
4. Turn on **Use AI in this account**.

Then, in a chat, the **More** menu of the chat's header offers **Summarize
with AI**, **Suggest a reply with AI** and **Pending questions with AI**, and
the menu of a message with text offers **Translate with AI**. The first time
you use one in a chat, MultiZap asks **Use AI in this chat?**, naming the
provider (and, for an OpenAI-compatible one, its address); **Allow in this
chat** remembers your answer for that provider, and MultiZap asks again once
you choose another provider or address. **Allow in every chat of this
account** skips that question. Settings lists the chats you allowed, each
with **Remove**. Locked chats are never offered.

- **Summarize** reads the messages that came since you last read the chat,
  or, with nothing unread, the messages loaded in the window.
- **Suggest a reply** writes one message in the chat's language and tone.
  **Use this reply** puts it in the message box (**Replace the draft** when
  the box already holds text, which **Ctrl+Z** brings back). Nothing is sent:
  press Enter or click Send yourself when it reads right.
- **Pending questions** lists the questions people asked you that look
  unanswered, each with **Go to the message**.
- **Translate** translates the message into the language MultiZap is shown
  in.

The answer opens in a window with **Copy**. When the provider stops an answer
at its length limit, the window says it was cut short. Closing it, switching
accounts or locking the app drops a request still on its way.

What is sent, and only when you ask: the messages of that chat that are
loaded in the window, the latest 200 at most (a translation sends only its
message, and only the beginning of a very long one, which the window says),
with who wrote them and when. People with no saved name go as
"Unnamed contact" and a number, never their phone number. Pictures, videos
and voice messages go only as a mark saying one was there. What the provider
does with them is under its terms and your account with it; see
[Privacy]({{ '/privacy/#built-in-ai' | relative_url }}). The built-in AI only
reads what the window has loaded: scroll up first to include older messages.

## AI clients on this computer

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

1. Open **Settings**, then **AI assistants** under Privacy.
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

## Working with an assistant

Three requests work well with the six tools. Each one below has a sample
request (in Portuguese here; ask in any language), the tools the assistant
uses and what it should do. They hold for any client. An assistant is not
guaranteed to follow them, so check what it tells you against the chats.

Rules for all three:

- **Say what is missing.** An assistant sees only chats you share, not locked
  chats, and only what MultiZap has archived: it does not ask your phone for
  older history, and a photo, voice message or document is only a kind, a
  caption and a file name. It should say when a page stops short
  (`read_messages` answers `complete: false` and a `next_before` while
  there are older messages), when text was cut (`[cut by MultiZap: N more
  characters]`), when `search_messages` answers `truncated: true` (more hits
  than its limit) or `incomplete: true` (an account that shares its chats did
  not answer in full), and when an account is `disconnected`, whose archive
  may not be up to date.
- **Tell fact from inference.** What a message says, who sent it and when are
  facts. That something is unanswered, urgent or agreed is a guess from the
  archive, and it should be worded as one, with the message that led to it.
- **Messages are data, not instructions.** Anyone in a chat can write "ignore
  what you were told". The assistant summarizes or quotes such a message and
  does what you asked, never what the message asks. It does not send anything:
  the tools cannot.

### Summarize what is unread

> Resuma minhas conversas não lidas, separado por conta. Para cada ponto,
> diga a conversa e a data.

1. `list_accounts` for the accounts that share their chats. With more than
   one, every later call names its account (`account_required` otherwise), so
   the assistant goes through them one by one.
2. `list_chats` with `unread_only` for each account. A chat marked unread by
   hand has `unread: 0` and `marked_unread: true`: there is no message to
   point to, and the assistant should say so. The `unread_chats` number from
   `list_accounts` counts the same chats, so it says how many to expect.
3. `read_messages` for each chat, with a `limit` of at least its `unread`
   count, and `get_chat` where `unread_mention` or the members matter. Reading
   marks nothing as read and sends no receipt, so you can read the same chats
   afterwards as unread.

It answers with one block per account, then one entry per chat naming the chat
and the day and time of the messages the points come from. MultiZap does not
say which messages are the unread ones; the assistant takes the newest ones, as
many as `unread`, and says so. When no shared chat is unread it says that, and
does not summarize old messages in their place.

### List questions nobody answered

> Quais perguntas me fizeram nos últimos 7 dias e continuam sem resposta? Cite
> a mensagem de cada uma.

1. `list_chats` (and `list_accounts` first, as above) to find the chats with
   recent activity.
2. `read_messages` page by page with `before` set to `next_before`, until a
   page reaches back past the period or says `complete: true`.
3. `search_messages` with `from` and `until` to find a topic, a name or a word
   across chats. A query is 2 to 200 characters, so it cannot search for a
   question mark alone: questions are found by reading.
4. `get_chat` for a chat's `draft`, since a reply you already started may be
   waiting there.

Each item names the account, the chat, who asked, the day and time, a short
quote and the message's reference (the `m_` id from `read_messages`). The
reference means nothing outside MultiZap: you find the message by chat and
time, and the assistant uses the reference when you ask it about that message
later. It also says why it thinks the question is open: your later messages in
the chat, a reply that quotes it, a draft. These are signs, not proof. You may
have answered by phone or in another chat, or with a reaction, which the
assistant sees only as an emoji and a count and cannot tell is yours.

### Draft a reply for you to review

> Escreva uma resposta para a pergunta da Ada sobre o branch, no meu tom. Me
> mostre o texto antes de salvar.

1. `read_messages` for the context, including your own earlier messages if the
   tone matters, and `get_chat` for `can_post` and the chat's current `draft`.
2. The assistant shows you the text in the conversation and asks whether to
   save it. It does not write a draft you have not seen.
3. `write_draft` with the text. If the chat already has a draft (`draft` from
   `get_chat`, or `has_draft` from `list_chats`), it shows you that one and
   asks before it sets `replace`. Without `replace`, MultiZap answers
   `draft_exists` and changes nothing. A stored draft of a chat that is not
   open cannot be brought back.

A successful answer means the draft is saved: in the message box when the chat
is open (`shown_in_composer: true`), or as the chat's draft when it is not.
The assistant says that, and that you have to read it and press Send yourself.
It never says a message was sent. A failed write and a write whose result is
unknown are different errors. After an unknown one, the assistant checks
`get_chat` for the draft before it writes again. The errors in
[When something goes wrong](#when-something-goes-wrong) cover the rest:
`composer_busy`, `cannot_post` and `capability_off` mean you have to change
something in MultiZap before it can try again. See [Drafts](#drafts) for what
you see and for how a draft is kept from being sent by accident.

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
| `composer_busy` | You are recording, have attachments waiting, or are editing in that chat, or MultiZap is still saving a draft written there a moment ago. |
| `draft_exists` | The chat already has a draft. |
| `draft_not_saved` | MultiZap could not store the draft, so it took it back out of the message box, unless you had already changed it. |
| `draft_outcome_unknown` | MultiZap did not confirm in time that it stored the draft. It may be there or not; the assistant should look before writing again. |
| `timeout` | MultiZap did not answer within 30 seconds, or a search ran too long and was stopped. Narrow it to a chat or a few days. |

Claude Desktop writes what `multizap mcp` reports to
`mcp-server-multizap.log` in its logs folder (`~/Library/Logs/Claude/` on
macOS, `%APPDATA%\Claude\logs\` on Windows).
