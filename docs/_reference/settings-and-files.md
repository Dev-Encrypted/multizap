---
title: Settings & Files
description: Settings and paths for the archive, configuration, caches, and logs.
nav_order: 0
---

## File locations

MultiZap follows each platform's conventions. Each linked number has its own
folder, `<id>` below, so files, caches, and keys never mix between numbers.
On Linux:

| What | Where | Notes |
| --- | --- | --- |
| Settings | `~/.config/multizap/settings.json` | JSON, safe to edit, or declared with the [Home Manager module]({{ '/download/' | relative_url }}); the app lock password and the locked-chats code are kept only as salted verifiers |
| Account list | `~/.config/multizap/accounts.json` | Which numbers are linked here and which one is showing |
| Session keys | `~/.local/state/multizap/accounts/<id>/session.db` | Deleting it unlinks that number |
| Message archive | `~/.local/state/multizap/accounts/<id>/archive.db` | Encrypted; the only copy of history WhatsApp will not send again |
| Per-number settings | `~/.local/state/multizap/accounts/<id>/settings.json` | Notifications, receipts, typing, automatic downloads, background history, the last open chat, the chat-list chip or label, the wallpaper, and what AI assistants may see |
| Stickers and packs | `~/.local/state/multizap/accounts/<id>/stickers/` | Plain WebP files, with a favorite's sound beside it; each pack is a folder |
| Wallpaper image | `~/.local/state/multizap/accounts/<id>/wallpaper.jpg` | Copy of the chosen picture (or `.png`, `.webp`, `.gif`) |
| Interface font | `~/.local/state/multizap/fonts/` | Copy of a font file chosen in **Settings > Text and zoom > Font**, kept until another file replaces it |
| Attachments, avatars | `~/.cache/multizap/accounts/<id>/` | Safe to delete; available files download again when viewed |
| Last run's log | `~/.local/state/multizap/multizap.log` | `--verbose` for more |
| The run before's log | `~/.local/state/multizap/multizap.previous.log` | Kept for one more start |
| Crash log | `~/.local/state/multizap/panic.log` | Safe to delete |
| Assistant channel | `$XDG_RUNTIME_DIR/multizap/mcp.sock` and `mcp.key` | Only while [AI assistants](#ai-assistants) are on; removed when MultiZap quits |

Back up the archive if you need its history. WhatsApp sends only recent
history to a new device, although MultiZap can request some older messages from
the phone. Clearing the media cache makes MultiZap download attachments again.
A message deleted for everyone, or deleted for you, takes its downloaded file
out of the media cache, unless another message uses the same file; a deleted
for everyone message also keeps no copy of its original in the archive. Files
in a download folder you chose stay.
Expired attachments may still be available through the phone.
If a downloaded file has gone when you try to open it, MultiZap says so and its
message offers the download again, without a restart.
A download is reported as complete only after its local path is recorded in
the archive. If that write fails, the attachment shows a failure instead;
the downloaded file is kept in its destination.
**Settings > Files > Storage used** shows how much space the account on screen
has in its media cache, split into images, videos and GIFs, stickers, and other
files. **Clear…** there deletes that account's cached attachments after asking:
its messages, its other caches, and the other accounts' files stay, and so do
files in a download folder you chose.
**Settings > Files > Change…** sends new downloads to another folder, leaving
earlier ones in place. New downloads use one fixed layout inside that folder:
`<account>/<chat name>/file`, where the account folder is the account's phone
number, such as `+15550001111` (`Account 1` until the number is known). Chat
names stay readable, with filesystem-unsafe characters replaced and long names
shortened. When two chats of one account would share a folder, the first keeps
it and the others become `Name (2)`, `Name (3)`, and so on; each chat keeps its
folder. New downloads use the current name; existing files are not moved.
The downloaded file itself goes there, without a second copy in the cache.
If the destination is unavailable, downloads fall back to the account's normal
cache as before. This also applies when the folder cannot accept new files or
publishing the downloaded file fails. Restarting removes unfinished downloads
from that account's chat folders, without following linked folders.
If an account or chat folder is a symbolic link, new downloads use the cache
instead.
Documents keep the name they were sent with; a
file already in the folder is never replaced, and the download becomes
`name (1).pdf`, `name (2).pdf`, and so on. Characters a file system refuses
become `_`.

On macOS, settings, state, and the logs are in
`~/Library/Application Support/io.github.dev-encrypted.multizap` and the caches in
`~/Library/Caches/io.github.dev-encrypted.multizap`. On Windows, settings are in
`%APPDATA%\dev-encrypted\multizap\config`, state and the logs in
`%LOCALAPPDATA%\dev-encrypted\multizap\data`, and the caches in
`%LOCALAPPDATA%\dev-encrypted\multizap\cache`.

MultiZap keeps to these folders: it never reads, moves, or changes the folders
of ZapFast or of ZapFast's earlier names (FastsApp), and a ZapFast running at
the same time is a separate app, linked as its own device. A single-number
setup from before 0.19 moves into
`accounts/1/` on first start, keyring key included; if that cannot finish (a
locked keyring, or a folder already in the way), MultiZap stops without moving
anything and says why in its log. If `accounts/1/` already holds a linked
session, MultiZap uses it and leaves any older files beside it alone; an older
MultiZap still installed can leave such files.

On Linux and macOS, MultiZap restricts its configuration, state, and cache
directories to your user (`0700`) and stops at startup if it cannot. Windows
uses the permissions inherited from your user profile.

## Archive encryption

The message archive is a SQLCipher database. Its key is a random 256-bit
secret in the OS credential store: Secret Service on Linux (GNOME Keyring, or
KeePassXC with Secret Service enabled), Keychain on macOS, or Windows
Credential Manager. Back up both the archive and its keyring entry: copying
only `archive.db` to another computer is not enough.

If the keyring is locked or unavailable, unlock it and click **Retry**;
MultiZap keeps the archive intact and waits before connecting. It never saves
a replacement plaintext archive.

A missing key is different from a locked keyring. Restore the original
credential store or profile location if you can. Deleting the archive or
creating new credentials will not help: neither can decrypt the existing
archive. If the key cannot come back, **Start over…** renames the unreadable
archive to `archive-unreadable-<date>.db`, forgets the linked session, and
shows the linking screen; linking again brings recent history back from your
phone. Remove the old MultiZap entry under **Linked devices** on the phone
afterwards. Your downloads folder and **Keep chats archived** choice carry over
without a restart.

Only the archive and its SQLite journal are encrypted. Session keys,
downloaded media, profile pictures, stickers, and settings are ordinary files;
use full-disk encryption for those, and for swap and backups. Keyring
unlocking does not protect against software running as you while you are
logged in.

When asking for help, report the OS, the app version, whether the profile was
moved or restored, and the error text with personal paths removed. Never
attach the archive, keys, or full logs from older releases.

## Settings

Changes on the Settings page are saved to `settings.json` immediately. The
search field at the top (`Ctrl+F`, Command+F on macOS) finds a setting by its
name or description, in the interface language or in English.
Settings show one page at a time: **Account**, **Appearance**, **Text and
zoom**, **Layout**, **Chats**, **Notifications**, **Audio and video**,
**Privacy**, **System**, **Files** and **About**, each in cards of related
settings. In a wide window
the pages stand in a menu at the left, each with its icon, the one on screen
highlighted. In a narrower one the list of pages comes first and each opens
in its place; Back or Escape returns to the list. The search looks through
every page and shows what it finds under each page's name; the menu dims the
pages with nothing found, and a click on one opens it and leaves the search.
Settings open on **Account** at first, and afterwards on the page you left.

**Appearance**

- **Theme**: dark, light, follow the system, Messages, or a local JSON
  palette from the themes folder, each shown with a few of its colours. See
  [Making a theme]({{ '/themes/' | relative_url }}).
  With **Follow system**, **Light theme** and **Dark theme** choose the
  palette for each of the system's modes (MultiZap's own by default); they
  are kept in `settings.json` as `theme_pair`, with each theme's last colours,
  so a file that goes missing keeps its look.
  **Messages** follows the system's light or dark appearance in macOS's
  greys, with bubbles shaped, spaced and coloured as Messages on the Mac
  draws them (yours in iMessage blue, shading deeper down the window), the
  Mac's system blue for buttons and highlights, a frosted header that
  messages scroll under, and photos without a bubble. Its sidebar and
  conversation show the desktop through the window where the platform
  offers a material: AppKit's on macOS, Mica on Windows 11 22H2 and later,
  and Hyprland's blur on Linux. Elsewhere, including other Linux desktops,
  where an unblurred desktop behind the sidebar would cost its text
  contrast, and in a window opened before choosing it on Windows or Linux,
  the window is opaque in the theme's colours; it turns translucent from
  the next window. On macOS, changing between an opaque and translucent
  theme replaces the window while keeping the current chat and connection.
  **Customize…** opens the theme editor, which saves a theme as a palette
  file in the themes folder and selects it; see
  [Making one in MultiZap]({{ '/themes/' | relative_url }}#making-one-in-multizap).
- **Accent colour**, **Your messages** and **Their messages**: colours of
  your own over the theme, without making a theme. Each offers eight ready
  colours, **Custom…** for any other, and **Theme's own** to go back. The
  accent also colours buttons, links and read ticks, and your own bubbles
  unless they have a colour of their own. Light and dark keep their own
  choices (`light_colors` and `dark_colors` in `settings.json`), so changing
  the theme keeps them; with **Messages**, an accent or a colour of your own
  for your messages replaces the blue. Text on a bubble stays readable: where the theme's text
  would fall under 4.5:1 on the colour you chose, it turns white or near
  black. **Customize…** starts from what the window shows, and saving the
  theme takes these colours into it.
- **Wallpaper**: WhatsApp's light and dark chat wallpaper colours, a colour
  of your own, one of eight gradients for each appearance, or a gradient of
  your own (its two colours, top to bottom or corner to corner), with or
  without doodles, which follow the gradient's colour beneath them.
- **Language**: the interface language, or **Auto** to follow the system.
  Brazilian Portuguese, European Portuguese, German, Spanish, Italian, French,
  Russian, Simplified Chinese, Traditional Chinese, Turkish, Indonesian,
  Javanese, Sundanese, Dutch, and Polish are available; otherwise English. Auto picks Brazilian Portuguese
  for a Brazilian system and European Portuguese for any other Portuguese one.
  Message contents, names, and logs are never translated.
- **Custom title bar** (Windows and Linux; on by default on Windows, off on
  Linux): MultiZap draws its own title bar instead of the desktop's, a slim
  bar across the top of the window with the MultiZap mark and name at the
  left and the window buttons at the corners, on the left or the right as
  GNOME's button layout says, or Windows' three square buttons. The bar
  drags the window and a double-click maximizes or restores it, and the
  window's edges resize it. Turning it on or off replaces the window at
  once, keeping the open chat and any call. Turn it off if your graphics
  driver draws a frameless window with a black band at the top, with clicks
  landing below where they are drawn, as some Intel drivers do. macOS always
  keeps its own traffic lights.

**Text and zoom**

- **Font**: **Inter** (the default), bundled with MultiZap and the same on
  every computer, **System**, the platform's own interface font, a font
  installed on this computer (**Installed font…**, searchable), or a font
  file (**Font file…**, TrueType or OpenType, a collection's regular face).
  MultiZap keeps a copy of a chosen file, so the original may move. A font of
  your own draws every weight with its one face, with Inter behind it for the
  characters it lacks; if it can no longer be read, MultiZap says so and
  goes back to Inter. Settings that still had the platform's font as the
  former default move to Inter once; choosing System afterwards sticks.
- **Message text size**: the size of messages, their quotes and the text you
  write, from 12 to 20 points (14.5 by default), apart from the zoom.
- **Zoom**: interface scale from 60% to 200%, with **+** and **−**, a menu of
  the usual sizes and **Reset**; also `Ctrl+Plus`, `Ctrl+Minus` and `Ctrl+0`.

**Layout**

- **Account column**: how your numbers stand at the window's left while two
  or more are linked: **Full** (picture, name, connection and unread chats),
  **Pictures only** (a narrow column of pictures ringed in their connection's
  colour, with the name in the tooltip), or **Hidden**. The column's header
  switches between the first two, and hides it. `account_column` in
  `settings.json`; the former `show_account_column` reads as Full or Hidden.
- **Open on**: the page every account opens on when MultiZap starts:
  **Chats**, **Calls**, **Updates**, **Communities** or **Last used page**.
- **Navigation rail**: which of **Calls**, **Updates**, **Communities**,
  **Unread in every account**, **Starred messages** and **Archived** the rail
  shows, and their order within the top and the bottom of the rail.
  **Archived** stays, as the only way to archived chats. A hidden page keeps
  its keyboard shortcut. **Restore defaults** puts the rail back.
- **Chat list density**: **Compact**, **Normal** or **Spacious** rows in the
  chat list.
- **Message previews**: each chat's last message under its name. Typing and
  drafts show either way.

**Chats**

- **Enter sends**: when off, Enter adds a line and `Ctrl+Enter` (Command+Enter
  on macOS) sends.
- **Pause other media while recording or playing**: pause music and videos in
  other apps while you record, or while a voice message, audio, or video plays
  with sound, and resume them afterwards. Linux and Windows only.
- **Download files automatically**: attachments up to 64 MiB download as they
  come into view. When off, click one to download it. Visible stickers still
  download automatically. Larger attachments download only when clicked.
- **Fetch older history**: off by default, and set for
  each number. When on, MultiZap asks the phone for older messages without you
  scrolling: the open chat first, then pinned chats and the ten most recently
  active ones (never channels). It sends at most one request every five
  minutes, since each one wakes the phone, and only while no other history request is waiting. Each chat is
  asked for at most five pages each time MultiZap runs, and a chat the phone
  does not answer goes to the back of the queue. Unanswered requests back off
  for that chat only; other chats keep the normal twenty-second gap. After
  three unanswered requests in a row, that chat's background recovery pauses
  until one of those requests gets a late reply, or MultiZap reconnects or
  restarts. This does not mark history complete or prevent manual requests.
  A matched background reply resets that chat's timeout count, even if late.
  Requests that cannot be sent still back off the whole account. Pages fetched
  this way go into the archive without moving the view. A chat the phone says
  has nothing older is not asked again.
- **Keep chats archived**: on by default. When off, a new message, received or
  sent, brings an archived chat back to the list. Applies to all accounts here
  whose phone has not sent its own **Keep chats archived**; once a phone has,
  MultiZap follows the phone for that account. It does not change the phone's
  setting.
- **Locked chats code**: the local code that opens the **Locked** tab. It hides
  chats and adds no encryption beyond the encrypted message archive.

**Notifications**

- **Desktop notifications**: for chats you are not looking at. Muted chats stay
  quiet. The bell beside each number in the account switcher turns the same
  setting off and on for that number without switching to it.
- **Show message content in notifications**: on by default. When off, every
  notification says only "New message" from MultiZap, without the chat, the
  sender, the text, or a picture, as behind the app lock, and plays only the
  message sound. Clicking one still opens the message. Applies to every
  account.
- **Limit repeat notifications**: off by default. Choose **Direct messages**,
  **Groups**, or **Direct messages and groups**. A limited chat sends one
  notification (and its sound), then stays quiet for 10 minutes. Reading the
  chat, here or on another device, starts over. In groups, a mention of you or a reply to you always
  notifies. Settings for this account.
- **Message sound** and **Mention sound**, under **Sounds**: Pidgin's sounds, the system sound,
  none, or an audio file. On macOS, Pidgin's sounds and the system sound play
  with the notification, so Do Not Disturb, Focus, and the notification
  settings for MultiZap silence them; an audio file of your own plays
  regardless.
- **Play sounds for group messages**: when off, only mentions and replies to
  you make a sound in groups.

**Audio and video**

- **Microphone**: what voice messages record from and calls send. **System
  default** follows the system's own default microphone as it changes.
- **Speaker**: what voice messages, videos, calls, their ringing, and the
  notification sounds MultiZap plays itself play through (the system sound,
  and on macOS every sound that plays with a notification, follow the
  system). The change waits until nothing plays: a sound already playing,
  or a video left paused, keeps the previous speaker until it ends or is
  closed, and the sounds after it use the new one. The next call starts on it.
- **Camera**: what video calls send. **First camera** is the first camera the
  machine reports, since cameras have no system default.

Each is kept in `settings.json` by the system's own id for the device, which
is what finds it again, so a renamed device keeps its place, together with the
name it was listed under. One that is unplugged stays picked and is shown by
that name as not connected (a choice saved by an older version shows its id
until the device is seen again, and a device seen under a new name takes it);
until it comes back the default stands in for it, and a call says so, by name.
The menus on the arrows of the call screen's mute, camera and speaker buttons
change only the call that is running, and the speaker button silences that
call here without changing anything saved. The lists are read again each time
Settings opens.

**Privacy** has three cards: **Messages**, what this computer tells your
contacts; **WhatsApp account**, kept on WhatsApp's servers; and **This
computer**.

- **Send read receipts**: the blue ticks others see, subject to the account
  setting below. When account read receipts are off, read ticks are also hidden
  on outgoing direct messages in the conversation, chat list, and Message info,
  as on the phone. Group receipts and voice-message played receipts are
  unaffected.
- **Show when you are typing**: send typing and recording state.
- **Last seen**, **Online**, **Profile photo**, **About**, **Groups**, **Read
  receipts**, **Calls**: your WhatsApp account privacy, stored on WhatsApp's
  servers and shared with your phone. They can be changed while connected.
- **Blocked contacts**: view your WhatsApp account’s blocked contacts and unblock
  them, including people without a local chat. Changes require a connection.
- **App lock**: hide MultiZap behind a password. See [App lock](#app-lock).
- **AI assistants**: the built-in AI, which summarizes a chat, suggests a
  reply, lists open questions or translates a message with the provider you
  choose, and the read-and-draft server for an AI client on this computer. See
  [AI assistants](#ai-assistants).

**System**

- **Keep running when the window closes** (Linux and Windows): keep MultiZap
  linked in the tray. With this off MultiZap has no tray icon; an icon already
  there leaves at the next start.
- **Show in the menu bar** (macOS): the menu bar icon. Closing the window
  always keeps MultiZap running in the Dock, which reopens it; **Quit**
  (Command+Q) quits. With this off MultiZap has no menu bar icon; an icon
  already there leaves at the next start, and **Start at login** opens the
  window, since the Dock cannot bring back a window that was never made.
- **Start at login**: start in the tray without a window, where the platform
  supports it. If the desktop's tray is not up yet, MultiZap waits up to 30
  seconds for it, then opens the window, since a desktop without a tray could
  not bring it back. On macOS this is a login item under System Settings >
  General > Login Items, which macOS may ask you to allow there; inside a
  Flatpak the desktop's background portal asks first.
- **Check for updates**: ask GitHub once a day whether a newer release exists.
- **Download updates automatically**: download and verify a new release in the
  background; restarting stays your choice. Package managers and Flatpak update
  MultiZap themselves.
- **Proxy**: for the WhatsApp connection, media, profile pictures, GIF search,
  Signal sticker imports, link previews for the messages you write, and update
  checks. It accepts `socks5h://host:port` (the proxy resolves names, as Tor
  expects), `socks5://host:port`, and `http://host:port`, each with an optional
  `user:password@`; a bare `host:port` is an HTTP proxy. Changing it reconnects
  at once. Empty uses `ALL_PROXY` or `HTTPS_PROXY` from the environment and
  honors `NO_PROXY`. A call's signaling goes through the proxy, but its audio
  and video do not: they travel over UDP straight to WhatsApp's call relays,
  which see this computer's address.
- **GIPHY API key**: for GIF search, unless the build includes one. Set
  `MULTIZAP_GIPHY_KEY` at compile time to include a default key.

**Account** edits your WhatsApp name, About, and picture, and unlinks this
computer. **Files** shows the archive, the downloads folder (which you can
change; earlier downloads stay where they are), and this run's log.

Some choices are made where they are used and remembered in `settings.json`:
the shortcut hints bar under the composer (its × hides it, and **Show shortcut
hints under the message box** in the Keyboard shortcuts dialog brings it back),
**Also save to your phone's contacts** in the new-contact dialog, voice
playback speed, the chat list and search pane widths, and the folder of the last
**Save as…**, which the next save dialog opens in.

Development builds also remember the window's size, position, and maximized
state in `settings.json`, including when reopening from the tray or a
notification. The window opens at the same size whatever the interface's
zoom. On Wayland the compositor controls placement, so MultiZap keeps the size
without choosing the position. These window changes and **Keep chats
archived** are not yet included in 0.19.0.

Labels always get a chip each, in a row under the filter chips, once a label
exists. They are kept in the message archive, next to your chats, and never
leave this computer. Sender pictures appear in groups only, and names from your
address book come before public profile names. Hiding the chat list (`Ctrl+B`)
collapses it to a column of avatars with unread badges.

Settings from earlier versions that no longer exist are ignored and dropped
the next time settings are saved. The two earlier media pause switches become
the one above: it stays on only if both were on.

## App lock

Like WhatsApp Web's screen lock, **Settings > Privacy > App lock** hides
MultiZap behind a password of at least six characters. MultiZap then starts
locked and locks again after 1 minute, 15 minutes (the default), or 1 hour
without input, a choice under **Lock after**; time hidden in the tray counts.
**Lock MultiZap** in the tray menu and `Ctrl+Shift+L` lock it at once.

While locked, the window shows only the lock screen. Messages keep arriving
but stay unread, and notifications say only "New message", without the chat,
sender, text, or picture. Clicking one opens the message after you unlock.
Voice messages and videos stop, and a recording in progress is discarded.

Wrong passwords make the next try wait, up to half a minute. **Forgot
password? Unlink this computer** is the only way back in without it: it
unlinks this computer and deletes the chats stored here. Any unlink, including
one from your phone, turns the app lock off.

The app lock keeps people using this computer out of your chats; it encrypts
nothing beyond the archive, and someone who can edit your files can remove it
from `settings.json`, which keeps only a salted PBKDF2 verifier of the
password. It is independent of the locked-chats code: unlocking one never
opens the other.

## AI assistants

**Settings > AI assistants** sets up the built-in AI and the read-and-draft
server. Under **Built-in AI**: the **Provider** (Anthropic, OpenAI-compatible
or Google Gemini), the **Model**, the **Address** of an OpenAI-compatible
server, and the **API key**, kept in the OS credential store (under the same
service as the archive's key, named `ai-anthropic`, `ai-openai` or
`ai-gemini`), never in `settings.json`, which records only which providers
have a key, and for the OpenAI-compatible one the address it was saved for
(`openai_key_origin`; the key goes nowhere else). **Use AI in this account**,
**Allow in every chat of this account** and the chats allowed are kept per
account and start off, the chats allowed with the provider and address they
were allowed for (`recipient`); unlinking an account turns them off again. See
[Built-in AI]({{ '/ai-assistants/#built-in-ai' | relative_url }}).

Under **AI clients on this computer**, it sets up the read-and-draft server that
`multizap mcp` offers AI clients; [AI assistants]({{ '/ai-assistants/' | relative_url }}) explains
what it does and how to connect a client. Nothing is shared until you make a
token and turn an account on.

- **Token**: one for the whole app. `settings.json` keeps only its SHA-256
  hash (`mcp_token_hash`) and when it was made (`mcp_token_created`); the token
  itself is shown once. **Make another** replaces it and **Revoke** removes it,
  and either disconnects every client. `mcp_ref_key`, made with the first
  token, is the random key behind the opaque references assistants see
  instead of chat and message ids, and behind the labels of unnamed people;
  revoking keeps it, so they stay the same.
- **Allow AI assistants**, per account (`mcp` in that account's
  `settings.json`): off by default. With it on, the chats shared are either
  **All** (`all_chats`) or **Chosen**, the ones ticked in the list (`chats`),
  which starts empty. Locked chats are never shared. Unlinking the account
  puts all of `mcp` back to these defaults: off, nothing chosen. So does the
  account starting to wait for a link (the QR or pairing code), and the file
  is saved so, in case MultiZap closed before an unlink's settings were saved.
- **Read messages**, **Search messages**, **Write drafts** (`read`, `search`,
  `draft`): on by default once the account is allowed. Search counts only
  while reading is on, since it returns messages: the page offers its switch
  only then, and `search` keeps its value for when reading returns.
- **Connected**: which clients are connected and since when, and when a
  connection was last refused.
- **Access log**: the account's latest 200 requests, with the time, client,
  tool, chat and result, never what was read or searched for. It lives in the
  account's encrypted `archive.db` and is kept for 30 days, at most 5,000
  entries: older entries are dropped when one is added and whenever the log is
  read; the page leaves them out even while it stays open. **Clear log**
  empties it, and unlinking the account deletes it with the archive. A request
  that outlived the link it was made under is not logged.

What assistants see of people and messages is not what `archive.db` holds: no
phone number or WhatsApp id reaches them. Chats and messages go out as opaque
references (`c_` and `m_`, made with `mcp_ref_key`), someone with no name
appears as "Unnamed contact" and an eight-character label that stays the same
for that account (in mentions too, including one MultiZap completed in an
unsent draft), a group with no subject as "Group", a contact card named by a
number as "Contact", and an account with no name as "Account" and its number
here. Numbers typed inside a message's text are content and pass as they are,
but a search matches only the text an assistant reads, so the number behind a
mention, or the number a contact card is named by, finds nothing. A quote of a
message from another chat travels only if that chat is shared too, and not
locked.

While any token exists, MultiZap listens for `multizap mcp` only on this
computer: a socket, `mcp.sock`, that only your user can open (mode `0600` in a
`0700` folder) in its runtime folder on Linux and macOS, and a port on
`127.0.0.1` on Windows. Each run writes a new secret, plus the port on
Windows, to `mcp.key` in that folder (`secret` and `port`). On every
connection `multizap mcp` sends a fresh random challenge and MultiZap answers
with an HMAC of it under the secret, which `multizap mcp` checks before it
presents the token. The secret itself never travels over the connection, and an
answer heard on one connection is worthless on the next, so a program that
took over the port of an earlier run never sees your token. The runtime folder is
`$XDG_RUNTIME_DIR/multizap` on Linux (`$XDG_RUNTIME_DIR/app/io.github.dev_encrypted.MultiZap`
in the Flatpak), `$TMPDIR/io.github.dev-encrypted.multizap` on macOS and
`%LOCALAPPDATA%\dev-encrypted\multizap\data.run` on Windows. Both files go
when the token is revoked or MultiZap quits.

The channel is bounded. At most four clients may be connected at once, and a
fifth is closed without an answer. Opening must finish within 5 seconds, with
lines of at most 4 KiB, or the connection is dropped. At most sixteen
connections may be opening at once, and they never take a connected client's
place: a seventeenth makes MultiZap drop the oldest opening, one it has not
answered yet first, so connections that open and say nothing cannot keep
`multizap mcp` out. On Windows any program on the computer can reach the
port; one that keeps opening connections as fast as it can may still make a
call fail now and then, and the next call connects again. A client may have
eight requests waiting for answers, and MultiZap stops reading from it until
one is written. Each answer must be taken whole within 10 seconds, however
the client reads it, or MultiZap closes the connection. A request may be up to
400 KiB, enough for the
longest draft, and an answer up to 4 MiB; a longer answer goes as an error.
Changing or revoking the token closes the connections made with the old one.
Turning off the last account that allows assistants closes every connection
too, and drops the answers not sent yet; MultiZap goes on listening only to
tell `multizap mcp` that no account shares its chats.

The log records only that the channel opened or closed and that a client
connected or disconnected. Connections refused or dropped, which any program
on the computer can cause, are summed up at most once a minute, with how many
and why the latest was. It never records the client's name, a token, a chat
or anything read. The client's name appears only on the
Assistants page, under **Connected**, and in the access log.

## Updates

With **Check for updates** on, MultiZap asks GitHub once a day for a newer
release. **Update** in the banner downloads and verifies it, and **Restart to
update** installs it when convenient. Downloads are checked against the
release's SHA-256 checksums, whose manifest must carry a valid Ed25519
publisher signature; a missing or invalid signature stops the update. The
updater keeps a backup and restores it if the new version cannot start.
Release builds also carry GitHub provenance attestations
(`gh attestation verify FILE -R Dev-Encrypted/multizap`).

The in-app updater handles portable downloads (keep `multizap-portable.txt`
beside the executable), the Windows installer, and the macOS app in
Applications. MultiZap has no package repository, so a DEB, RPM or Flatpak
bundle is replaced by installing the new file, a Nix or Cargo installation is
updated with its own tool, and an AppImage is replaced by downloading the new
one.

## The log

Each run starts `multizap.log` afresh and records warnings and errors, never
message contents, phone numbers, or keys; with `--verbose` it records more
detail, still without them, and any WhatsApp id found in a line is masked.
Include the end of this file when
reporting an issue. **Settings > Files > Log > Open** shows it. The run before
is kept beside it as `multizap.previous.log`: if MultiZap froze and you had to
restart it, that file holds what happened.

During a call the log also records the call's numbers every few seconds: the
video rate, loss and keyframes in each direction, and the audio devices'
health. They are counts and sizes only.

### Saving a call's video for diagnosis

To work on a video call's picture quality, start MultiZap with
`MULTIZAP_CALL_VIDEO_DUMP` set to a folder. Each video call then writes the
video it sends and the video it receives there, as raw H.264
(`<time>-<call>-sent.h264` and `-received.h264`), which `ffmpeg` and media
players read. Nothing is written without the variable. The files are the
picture of both people on the call, so only set it for a call whose other side
agreed, and delete the files when you are done.

### Saving a call's audio for diagnosis

To work on echo cancellation, start MultiZap with `MULTIZAP_CALL_AUDIO_DUMP` set
to a folder. Each call's microphone stream then writes four files there,
`<time>-<stream>-reference.wav` (the other side's voice as your speaker played
it), `-microphone.wav` (your microphone before any processing), `-output.wav`
(what was sent after echo cancellation, noise suppression and level control),
all mono 16 kHz, and `-order.csv`, which lets a developer replay the recording
through the echo canceller exactly as the call ran it
(`cargo run --release --example aec_replay -- <folder>/<time>-<stream>-reference.wav`,
with the options listed at the top of `examples/aec_replay.rs`).
Nothing is written without the variable. The files are both people's voices,
so only set it for a call whose other side agreed, and delete the files when
you are done.

## Chat exports

Choose **Export chat…** from a conversation's menu to save all of its locally
stored messages as a UTF-8 text file. **Include downloaded attachments (ZIP)**
adds the existing files and `_chat.txt` to one ZIP. The text uses UTC timestamps
and preserves multiline messages and captions. Missing attachments are listed as
unavailable; this never downloads files or requests older history from the phone.

Exports are unencrypted. Locked chats cannot be exported. Cancel stops the job;
locking the app, clearing/deleting the chat or unlinking the account also cancels
it. A cancelled or failed export removes its partial files and preserves an
existing destination. Completed exports remain where you chose to save them.
