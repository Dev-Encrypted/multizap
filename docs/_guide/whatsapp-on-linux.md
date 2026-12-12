---
title: WhatsApp on Linux
description: WhatsApp has no Linux app. MultiZap is a native WhatsApp client for Linux, with downloads for Debian, Ubuntu, Fedora, openSUSE, Nix, Flatpak and AppImage.
permalink: /whatsapp-on-linux/
nav_order: 4
seo:
  title: "WhatsApp for Linux: a Native App"
alternates:
  - lang: en
    url: /whatsapp-on-linux/
  - lang: pt-BR
    url: /pt-br/
---

WhatsApp makes apps for phones, Windows and macOS, and none for Linux. On a
Linux desktop you have three choices:

- **WhatsApp Web in a browser tab.** It works everywhere, but it is a tab:
  it closes with the browser, and the page with its browser processes takes
  about a gigabyte of memory.
- **An app that wraps WhatsApp Web.** It gives WhatsApp a window and a tray
  icon, but inside it is still the web page and a browser engine.
- **A native client such as MultiZap.** It speaks WhatsApp's linked-device
  protocol itself, with no web page and no browser engine.

MultiZap is a single binary written in Rust. MultiZap itself has not been
measured yet. ZapFast, the project it is a fork of, was measured in Linux tests:
it opened in under a second and used about 200 MB of memory, against 1.13 GB
for WhatsApp Web and its Chromium processes. [See the measurements]({{ '/benchmarks/' | relative_url }}).

<img class="VPImage dark" src="{{ '/screenshot.png' | relative_url }}" alt="MultiZap showing a conversation with an attachment, voice messages, reactions, a quoted reply, and a link preview" width="1800" height="1360">
<img class="VPImage light" src="{{ '/screenshot-light.png' | relative_url }}" alt="MultiZap showing a conversation with an attachment, voice messages, reactions, a quoted reply, and a link preview" width="1800" height="1360">

## Install it

Download the file for your system from the [Download page]({{ '/download/#linux' | relative_url }}):
a `.deb` for Debian, Ubuntu, Linux Mint and Pop!_OS, an `.rpm` for Fedora and
openSUSE, a Flatpak bundle, an AppImage (which also suits Arch, Manjaro,
CachyOS and Omarchy), or the plain `.tar.gz` archive, for Intel/AMD or ARM
processors (the Flatpak bundle is for Intel/AMD only). Nix users can install
from the flake and Home Manager. MultiZap has no package repository yet, so
these are installed by hand, and the page says how.

Then open MultiZap and link it from your phone, under **Linked devices**,
with the QR code or a code sent to your number. [Getting started]({{ '/getting-started/' | relative_url }})
walks through it.

## What it does on Linux

- **Your chats, stored on your computer.** Messages are kept in an encrypted
  file, with the key in your desktop's keyring, and older messages come from
  your phone as you scroll.
- **Voice and video calls.** Place and answer one-to-one calls, with your
  choice of microphone, speaker and camera.
- **It stays running.** Closing the window keeps MultiZap in the tray, and
  notifications open the chat at the message they announced.
- **Your desktop's look.** Light, dark or the system's, your own colour
  themes, and on Omarchy your desktop theme.
- **Several numbers.** Link more than one WhatsApp number and switch between
  them in one window.

[Everything MultiZap does]({{ '/what-is-multizap/' | relative_url }}), and what it does not do yet.

## Questions

### Can you install WhatsApp on Linux?

Not WhatsApp's own app: there isn't one. You can use WhatsApp Web in a
browser, or install a client such as MultiZap, which links to your account
the way WhatsApp Web does.

### How do I use WhatsApp on Ubuntu?

Install the `.deb` from the [Download page]({{ '/download/#debian-and-ubuntu' | relative_url }})
with `sudo apt install ./multizap_*_amd64.deb`, open MultiZap from your apps,
and scan the QR code with your phone under **Linked devices**.

### Does my phone need to stay on?

No. MultiZap is a linked device, like WhatsApp Web, so it sends and receives
messages while your phone is off. Older history comes from your phone, so
scrolling further back than MultiZap has stored waits for the phone to be
online.

### Is it free?

Yes. MultiZap is open source under the MIT licence, and the code is
[on GitHub](https://github.com/Dev-Encrypted/multizap).

### Is it safe for my account?

MultiZap is an unofficial client, and using one may be against WhatsApp's
terms. It links as a normal companion device and never automates or sends
messages in bulk (an [AI assistant]({{ '/ai-assistants/' | relative_url }}) you connect can only
write drafts you send yourself), but WhatsApp may still restrict accounts that use
unofficial clients. [Account safety]({{ '/what-is-multizap/#account-safety' | relative_url }}) says
more.
