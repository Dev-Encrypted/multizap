---
title: What is MultiZap?
description: Why MultiZap exists, what it supports, and its current limitations.
redirect_from:
  - /what-is-fastsapp/
nav_order: 0
seo:
  title: What is MultiZap? An Open-Source WhatsApp Client
---

## Why MultiZap

WhatsApp has no official Linux app. MultiZap is a native WhatsApp client
written in Rust with [egui](https://www.egui.rs) and
[fastframe](https://fastframe.dev), the framework behind a family of native
desktop apps. It connects through
[whatsapp-rust](https://github.com/oxidezap/whatsapp-rust). MultiZap is a
single binary with no browser engine and uses a layout similar to WhatsApp Web.
MultiZap itself has not been measured yet. ZapFast, the project it is a fork
of, was measured in Linux tests: it opened in under a second and used about
200 MB of idle RAM, compared with 1.13 GB for WhatsApp Web and its Chromium
processes.
[See the measurements]({{ '/benchmarks/' | relative_url }}).

<img class="VPImage dark" src="{{ '/screenshot.png' | relative_url }}" alt="MultiZap showing a conversation with an attachment, voice messages, reactions, a quoted reply, and a link preview" width="1800" height="1360">
<img class="VPImage light" src="{{ '/screenshot-light.png' | relative_url }}" alt="MultiZap showing a conversation with an attachment, voice messages, reactions, a quoted reply, and a link preview" width="1800" height="1360">

## What it does

- **Stores your chats.** MultiZap links as a companion device and stores
  messages in an encrypted SQLite file per account. History remains after
  restart, and older messages are fetched from your phone as you scroll.
- **Sends common message types.** Send formatted text, replies, edits,
  reactions, forwards, pictures, files, stickers, GIFs, and recorded voice
  messages. You can add captions to attachments and send one photo as a
  WhatsApp view-once message.
- **Makes calls.** Place and answer one-to-one voice and video calls, with
  mute, camera and a choice of microphone, speaker and camera, and see every
  call, group calls included, in its chat and on the Calls page.
  [Calls]({{ '/using-multizap/#calls' | relative_url }}).
- **Plays media in the chat.** Voice messages, videos, round video messages,
  GIFs, animated WebP and supported Lottie stickers, and the sound of audio stickers play in place. H.264 videos in MP4 files play
  after downloading to the local cache; other formats open in your system
  player. [Download limits and playback controls]({{ '/using-multizap/#videos-and-photos' | relative_url }}).
- **Uses interactive messages.** Business templates show their text, images,
  and options. Reply buttons and simple lists send the selected response with
  a quote, web links open in your browser, and copy-code buttons use the clipboard. [See examples and limitations]({{ '/using-multizap/#interactive-messages' | relative_url }}).
- **Uses consistent names.** Address-book names take priority over public
  WhatsApp profile names for chats, mentions, replies, and notifications.
- **Runs in the background.** Closing the window keeps MultiZap in the system
  tray. Notifications can show the chat picture and open the chat at the
  message they announced. Supported desktops show the unread count on the app
  icon in the taskbar or the macOS Dock; on Windows, the count appears while the window
  has a taskbar button. Muting a chat also mutes it on your phone.
- **Keeps several numbers.** Link more than one WhatsApp number and switch
  between them in one window.
- **Keeps chats private on this computer.** The archive is encrypted with a
  key in your OS keyring, locked chats stay hidden behind a local code, and an
  optional app lock hides the whole window behind a password.
- **Copies message text.** Select part of a message or copy across messages
  with the time, date, and sender included.
- **Works with AI assistants, if you want.** Off until you turn it on: an AI
  client on this computer, such as Claude Desktop or Claude Code, can read and
  search the chats you choose and write drafts that you review and send
  yourself. [AI assistants]({{ '/ai-assistants/' | relative_url }}).

## What it does not do yet

These are current implementation limits, not permanent product exclusions.
Feature requests can be discussed within the project's
[product boundaries](https://github.com/Dev-Encrypted/multizap/blob/main/CONTRIBUTING.md#before-opening-an-issue).
MultiZap does not currently support:

- Screen sharing; video status posts. Group calls
  and call links work, as an experiment (see the guide).
- Playing videos outside the supported H.264 MP4 format in the app; they open
  in your system player. Attachments over 64 MiB download only when you click
  them, never automatically.
- Interactive forms, payments, shopping flows, carousel selections, or forwarding
  interactive messages. Use these in WhatsApp Web or on your phone. Embedded
  videos, documents, and templates without readable text
  also need another client.

In **0.19.0**, **Delete for me** for individual messages affects only the local
copy. Syncing these deletions with the phone and other linked devices is now
implemented on main, but has not yet been released. See
[deletion behavior]({{ '/using-multizap/#writing' | relative_url }}).

When reporting [an issue](https://github.com/Dev-Encrypted/multizap/issues), include
what happened, what you expected, and when it happened. This helps match the
problem to the log in the state directory.

## Account safety

MultiZap is an **unofficial** client. Using it may be against WhatsApp's terms
of service. It uses WhatsApp's companion-device protocol, sends normal
receipts, and does not automate or send messages in bulk. Even the optional
[AI assistants]({{ '/ai-assistants/' | relative_url }}) only read and write drafts: every message
is sent by your own click. WhatsApp may still
restrict accounts that use unofficial clients. Use an official client if you
cannot accept that risk.

## Prior art

MultiZap connects through
[whatsapp-rust](https://github.com/oxidezap/whatsapp-rust), which grew out
of the [whatsmeow](https://github.com/tulir/whatsmeow) lineage. WhatsApp
Web defines the companion-device model. MultiZap shares its foundation with
[Spotifast](https://spotifast.rocks), a native client for Spotify by the author
of ZapFast. Both are built on [fastframe](https://fastframe.dev), the shared
foundation for native Rust apps built with [egui](https://www.egui.rs).

MultiZap is an independent project, not affiliated with or endorsed by
WhatsApp LLC or Meta. WhatsApp is a trademark of WhatsApp LLC.
