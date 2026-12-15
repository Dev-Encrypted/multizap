---
title: Privacy policy
description: What MultiZap keeps on your computer, every connection it makes and why, what it never does, and how to delete your data.
redirect_from:
  - /privacy-policy/
nav_order: 2
---

MultiZap is a WhatsApp client that runs on your computer. It has no server, no
account system and no telemetry of its own. Your messages go between this
computer and WhatsApp, and nowhere else, with one exception that only you can
switch on: an [AI assistant]({{ '/ai-assistants/' | relative_url }}) that you
connect. It is off until you turn it on, for an account and then for the chats
you choose. Then the messages and unsent drafts of those chats, which can hold
personal data, are handed to the AI client you set up, and a hosted client
sends them on to the company that runs it. MultiZap has no agreement with any
such provider and never talks to one itself. This page says what that means in
practice: what stays here, which connections the app makes and when, and how to
remove your data. It describes what MultiZap's code does, and it is kept in
step with the code.

MultiZap is an independent project, not affiliated with WhatsApp or Meta.
WhatsApp's own terms and privacy policy govern your WhatsApp account and what
WhatsApp does with the messages and data it receives.

## What stays on your computer

Everything MultiZap stores is stored on this computer, in folders of its own,
one set per linked number. [Settings & Files]({{ '/settings-and-files/' | relative_url }})
lists every path for Linux, macOS and Windows.

- **Messages.** The message archive (`archive.db`) holds your chats, messages,
  contacts, drafts, stars and the keys needed to download attachments again. It
  is encrypted with SQLCipher. Its key is a random 256-bit secret kept in your
  system's credential store (Secret Service on Linux, Keychain on macOS,
  Credential Manager on Windows), not next to the archive.
  See [Archive encryption]({{ '/settings-and-files/#archive-encryption' | relative_url }}).
- **The link to your phone.** The session keys that make this computer a
  linked device live in `session.db`. This file is an ordinary database file,
  not encrypted by MultiZap.
- **Attachments and pictures.** Downloaded media, profile pictures and the
  recent stickers from your phone are in the account's cache folder; stickers
  you saved and the chat wallpaper are in its state folder. These are ordinary
  files, not encrypted by MultiZap. Use full-disk encryption if the computer
  can be lost or shared.
- **Settings.** `settings.json` is a plain file. It holds your preferences and,
  if you entered them, the proxy address (with its user name and password) and
  your GIPHY key. The app lock password and the locked-chats code are kept only
  as salted verifiers, never as the password or code.
- **Logs.** `multizap.log` records warnings, errors and short status lines of
  the run, and `multizap.previous.log` the run before. `panic.log` has one line
  per crash: the time, the version, the thread and the place in the code,
  without the crash's message. MultiZap's code is written never to log message
  contents, phone numbers, keys or pairing codes, and lines from the WhatsApp
  library are reduced to fixed categories before they are written. Logs stay on
  your computer until you send one. If you attach one to an issue, read it
  first. See [The log]({{ '/settings-and-files/#the-log' | relative_url }}).

Some local channels use only this computer: a second launch of MultiZap asks
the running one to show its window, and the assistants channel described below
accepts connections only from this computer.

## Connections MultiZap makes

MultiZap talks to the services below, and only to them. Each one sees your
computer's internet address, as any server you connect to does. The
[proxy setting]({{ '/settings-and-files/#settings' | relative_url }}) sends all
of these except a call's audio and video through a proxy you choose (the
`ALL_PROXY` and `HTTPS_PROXY` variables are used when it is empty).

| Who | When | What they receive |
| --- | --- | --- |
| **WhatsApp** | Whenever MultiZap is linked and online | Everything a linked WhatsApp device exchanges: your messages (end-to-end encrypted), receipts, presence, profile and group changes, attachments you send, and requests for older history, which your phone answers. MultiZap uses the [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) library for this. Attachments, profile pictures and channel pictures download from addresses WhatsApp gives. A call's audio and video travel directly to WhatsApp's call relays, outside any proxy. |
| **GitHub** | When MultiZap starts and then once a day while it runs, if **Settings > System > Check for updates** is on (it is by default); and when you download an update | A request to `api.github.com` for the newest release of MultiZap's repository, naming the app and its version (`MultiZap/<version>`), and, for an update, the release files from `github.com` and its release-asset hosts. Nothing about you or your chats is sent. Turn the setting off and MultiZap never contacts GitHub. Downloading an update automatically is off unless you turn it on. |
| **GIPHY** | When you open the GIF tab of the picker or search it, and when you send a GIF | The search words (or a request for trending GIFs), the GIPHY API key and the page of results wanted, then the thumbnails and animations of the results shown, and, for the GIF you send, its video. The key is yours (**Settings** or the GIF tab asks for one) unless the build you run includes a default one. With no key, MultiZap sends nothing to GIPHY. |
| **The site you link** | When you write a new text message with a web link and pause | MultiZap fetches that page, and the picture its page names, to build a preview card, and sends the card with your message. The site sees MultiZap's address and the name `MultiZap/<version>`. Only the web address you typed is requested, never your chats, and never an address on your own computer or network. If your phone has **Disable link previews** on, MultiZap makes none. Clicking the cross on the card sends the link without a preview. See [Writing]({{ '/using-multizap/#writing' | relative_url }}). |
| **Signal's sticker servers** | Only when you import a Signal sticker pack from a link | A request to `cdn.signal.org` for that pack. |

Clicking a link in a message opens it in your default browser, which then
contacts that site as any browser would. Opening `developers.giphy.com` from
the GIF tab works the same way. MultiZap makes no other connection, and none
to a server of its own.

## What MultiZap never does

- It has no telemetry: no usage statistics, no crash reports sent anywhere, no
  analytics, no advertising.
- It has no server of its own and no MultiZap account. The only account is your
  WhatsApp one, linked from your phone.
- It does not send your messages, contacts or files to any third party. The
  services above receive only what the table lists. The one way your chats can
  reach someone else's service is an AI assistant that you connect yourself,
  described next.
- It writes nothing on your behalf: no bots, no automatic or scheduled
  replies, no bulk messages. What reaches WhatsApp is what a linked device
  exchanges while you use it, such as your messages, the read receipts your
  settings allow and requests for older history. See
  [Account safety]({{ '/what-is-multizap/#account-safety' | relative_url }}).

## AI assistants

[AI assistants]({{ '/ai-assistants/' | relative_url }}) are off until you turn
them on, for each account separately and then for the chats you choose.
When on, an AI client that you set up on this computer, such as Claude Desktop
or Claude Code, starts `multizap mcp`, which talks to the running MultiZap
over a channel that only this computer can reach and that needs a token you
made. The client can list your chosen chats, read and search them in the local
archive, and write a draft that you review and send yourself. It cannot send,
react, mark as read, delete or do anything else on WhatsApp. Locked chats are
never shared, and nothing is shared while the app lock is up. Chats and people
reach the assistant by name or by a stand-in label, never by their phone
number; a number someone wrote inside a message is part of that message and
is passed on as written.

MultiZap sends nothing anywhere for this feature. But what the assistant reads
is handed to the AI client, and that client sends it to the company that runs
it, under that company's terms. Share only chats you are comfortable with
reaching that provider. The Assistants page keeps a log of each request (the
time, client, tool, chat and outcome, never the content), which **Clear log**
empties. Unlinking an account turns its sharing off again.

## Deleting your data

- **Unlink this computer** (Settings > Account) removes the device from
  WhatsApp, empties the account's message archive, and deletes its session
  keys, downloaded media and profile pictures. The same happens when you remove
  MultiZap under **Linked devices** on your phone. If WhatsApp does not confirm
  the unlink, your phone may still list the device, and you can remove it there.
- **Remove this account** (shown instead when several numbers are linked)
  unlinks that number and deletes all its folders, state and cache, and the
  archive key from your credential store.
- **Clear** under **Settings > Files > Storage used** deletes one account's
  downloaded attachments and keeps its messages. Files saved in a download
  folder you chose are never deleted by MultiZap.
- To remove everything, unlink or remove each account, quit MultiZap, delete the
  folders listed in [Settings & Files]({{ '/settings-and-files/#file-locations' | relative_url }}),
  and delete the credential-store entries named `io.github.dev_encrypted.MultiZap`.
  Unlinking leaves your settings, saved stickers, wallpaper, logs and any files in
  a download folder you chose where they are.

Anything WhatsApp already holds, such as messages you sent and your profile, is
WhatsApp's to keep or delete under its own terms. MultiZap cannot delete it.

## Questions and changes

Questions, concerns and corrections go in an
[issue on GitHub](https://github.com/Dev-Encrypted/multizap/issues/new/choose).
Please do not paste message contents, phone numbers or an unread log into a
public issue. When a change adds a connection or stores something new, this page
changes in the same release, and its history is in the
[repository](https://github.com/Dev-Encrypted/multizap/commits/main/docs/_reference/privacy.md).
