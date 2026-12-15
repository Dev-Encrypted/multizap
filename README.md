<p align="center">
  <img src="docs/assets/images/logo.svg" alt="MultiZap logo" width="88" height="88">
</p>

<h1 align="center">MultiZap</h1>

<p align="center"><strong>WhatsApp, native and fast.</strong><br>A lightweight WhatsApp app for Linux, macOS, and Windows.</p>

<p align="center">
  <a href="https://dev-encrypted.github.io/multizap/download/"><strong>Download</strong></a> ·
  <a href="https://dev-encrypted.github.io/multizap/getting-started/">Getting started</a> ·
  <a href="https://dev-encrypted.github.io/multizap/using-multizap/">User guide</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

<p align="center">
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Built_with-Rust-00a884" alt="Built with Rust"></a>
  <a href="https://dev-encrypted.github.io/multizap/download/"><img src="https://img.shields.io/badge/Linux_%C2%B7_macOS_%C2%B7_Windows-24292f" alt="Linux, macOS, and Windows"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-00a884" alt="MIT license"></a>
</p>

MultiZap is a fork of [ZapFast](https://github.com/crmne/zapfast) by Carmine
Paolino, released under the same MIT license, that adds several WhatsApp
accounts open side by side. It is an independent project and is not affiliated
with ZapFast, WhatsApp or Meta.

MultiZap is a WhatsApp client written in Rust with
[egui](https://www.egui.rs) and [fastframe](https://fastframe.dev), the
framework behind a family of native desktop apps. It links to your phone as a
companion device through
[whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) and has no browser
engine. MultiZap has not been measured yet. ZapFast, the project it is a fork
of, was measured on Linux: it opened in under a second and used about 200 MB of
idle RAM, against 1.13 GB for WhatsApp Web.
[See the measurements](https://dev-encrypted.github.io/multizap/benchmarks/).

The interface is available in English, Chinese (Simplified and Traditional),
Dutch, French, German, Indonesian, Italian, Javanese, Polish, Portuguese
(Brazil and Portugal), Russian, Spanish, Sundanese, and Turkish.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshot-light.png">
  <img src="docs/screenshot.png" alt="MultiZap showing a conversation with an attachment, voice messages, reactions, a quoted reply, and a link preview">
</picture>

<details>
<summary><strong>Watch MultiZap in action</strong></summary>

https://github.com/user-attachments/assets/2bf86b54-45fc-4add-8de7-c426c3cdad9b

</details>

[Features](#your-chats-on-your-desktop) · [Install](#install) · [Link your phone](#link-your-phone) · [Help](#guides-and-help)

## Your chats, on your desktop

| Feature | What you can do |
|---|---|
| **Messages** | Send formatted text, replies, edits, reactions, forwards, pictures, files, stickers, GIFs, polls, and voice messages. |
| **Media in the chat** | Play voice messages, videos, round video messages, GIFs, and animated stickers in place. |
| **Your history** | Keep your chats in an encrypted archive on this computer, fetch older messages from your phone as you scroll, and export locally saved chat history as text or a ZIP with downloaded attachments. |
| **Several numbers** | Link more than one WhatsApp number and switch between them in one window. |
| **Desktop controls** | Use keyboard shortcuts, select and copy text across messages, and stay linked in the tray with notifications. |
| **Themes** | Choose light, dark, system appearance, or custom colours. On Omarchy, follow your desktop theme. |
| **Privacy** | Hide locked chats behind a code, or the whole window behind an app lock. Nothing goes to a server of ours. |
| **AI assistants** | Off until you turn it on: let an AI client on this computer read the chats you choose and write drafts that you send yourself. What it reads goes to its provider. |

## Install

Download MultiZap from the [GitHub release](https://github.com/Dev-Encrypted/multizap/releases/latest)
or the [Download page](https://dev-encrypted.github.io/multizap/download/), which lists
every file for your system:

- **Windows:** the installer (`.msi`, needs no administrator rights) or a portable ZIP,
  for most PCs and for ARM.
- **macOS:** the disk image (`.dmg`), Apple Silicon and Intel in one. It is not always
  notarized by Apple: the Download page says how to open it the first time.
- **Linux:** a `.deb`, an `.rpm`, an AppImage, a Flatpak bundle, or the `.tar.gz`
  archive, each for Intel/AMD or ARM (the Flatpak bundle for Intel/AMD only); or Nix.

MultiZap has no apt, dnf or pacman repository, Homebrew tap, AUR package or Flathub
entry yet. [Getting started](https://dev-encrypted.github.io/multizap/getting-started/)
shows how to build from source.

## Link your phone

1. Open MultiZap. It shows a QR code.
2. On your phone, open WhatsApp, then **Settings**, **Linked devices**,
   **Link a device**, and scan the code. Or click **Link with phone number**
   and enter the eight-character code on your phone.
3. Your recent chats arrive from the phone. Older messages follow as you
   scroll up.

The link survives restarts, and your phone does not need to stay online to
read what MultiZap has already stored. See
[Getting started](https://dev-encrypted.github.io/multizap/getting-started/) for the full
walkthrough and [How it links](https://dev-encrypted.github.io/multizap/how-it-links/) for the
details.

## Guides and help

The complete guide lives at **[dev-encrypted.github.io/multizap](https://dev-encrypted.github.io/multizap/)**.

| You want to… | Read |
|---|---|
| Know what MultiZap does and does not do yet | [What is MultiZap?](https://dev-encrypted.github.io/multizap/what-is-multizap/) |
| Link your phone or build from source | [Getting started](https://dev-encrypted.github.io/multizap/getting-started/) |
| Learn messages, stickers, polls, and shortcuts | [Using MultiZap](https://dev-encrypted.github.io/multizap/using-multizap/) |
| Find settings, stored files, encryption, the app lock, and updates | [Settings and files](https://dev-encrypted.github.io/multizap/settings-and-files/) |
| Make your own theme | [Making a theme](https://dev-encrypted.github.io/multizap/themes/) |
| Understand what stays on this computer | [How it links](https://dev-encrypted.github.io/multizap/how-it-links/) |
| Know what MultiZap stores and which connections it makes | [Privacy policy](https://dev-encrypted.github.io/multizap/privacy/) |
| Connect Claude or another AI client to your chats | [AI assistants](https://dev-encrypted.github.io/multizap/ai-assistants/) |
| Understand account risk | [Account safety](https://dev-encrypted.github.io/multizap/what-is-multizap/#account-safety) |
| Report a bug or propose a feature | Read [Contributing](CONTRIBUTING.md), then use the [issue forms](https://github.com/Dev-Encrypted/multizap/issues/new/choose). |

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening an issue or pull
request. To look at the interface without a WhatsApp account, run:

```sh
cargo run --features demo -- --demo
```

[AGENTS.md](AGENTS.md) describes the architecture, [DEMO.md](DEMO.md) the
demo pages, screenshots, and recorded tours, and
[PACKAGING.md](PACKAGING.md) releases and packages.

Native notifications use Fastframe on Linux, macOS and Windows. MultiZap keeps
its account/chat routing, privacy settings, notification limits and sound
previews. Clicks open the announced message; reading a chat withdraws its
tracked notifications. OS permissions and notification presentation still apply.


## More native apps

**Want Spotify just as fast and native?** [Spotifast](https://spotifast.rocks)
is a native Spotify client by the author of ZapFast. It and MultiZap are
built on [fastframe](https://fastframe.dev).

## Acknowledgements

MultiZap uses [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust),
[egui](https://www.egui.rs), [fastframe](https://fastframe.dev), the
[Inter](https://rsms.me/inter/) typeface and Noto Color Emoji (OFL),
[Phosphor](https://phosphoricons.com) icons (MIT), and
[Lucide](https://lucide.dev) icons (ISC) for the chat wallpaper doodles. The
notification sounds are [Pidgin](https://pidgin.im)'s, under the
GPL-2.0 (see `assets/sounds/`).

MultiZap is an unofficial client and is not affiliated with WhatsApp or Meta.
Using an unofficial client may be against WhatsApp's terms of service and
could get an account suspended. Use it at your own risk. WhatsApp is a
trademark of WhatsApp LLC.

Licensed under the [MIT License](LICENSE).

## Star history

<a href="https://www.star-history.com/?repos=Dev-Encrypted%2Fmultizap&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=Dev-Encrypted/multizap&amp;type=date&amp;theme=dark">
    <img alt="MultiZap GitHub stars over time" src="https://api.star-history.com/chart?repos=Dev-Encrypted/multizap&amp;type=date">
  </picture>
</a>
