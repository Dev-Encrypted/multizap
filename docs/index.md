---
layout: home
title: MultiZap
markdown_styles: false
description: A free, open-source WhatsApp client for Linux, Mac and Windows, with no browser engine inside. Chats, calls, voice messages and several numbers.
seo:
  title: "MultiZap: native WhatsApp client for Linux, Mac and Windows"
  full_title: true
  share_title: "MultiZap: WhatsApp, native and fast"
  share_description: A WhatsApp client for Linux, Mac and Windows with no browser engine inside. Free and open source.
  image:
    path: /assets/images/social-card.png
    alt: "MultiZap: WhatsApp, native and fast. A desktop app with no browser inside, with the MultiZap window below showing a demo group chat."
    width: 1200
    height: 630
permalink: /
download:
  linux_command: 'curl -fLo multizap.AppImage https://github.com/Dev-Encrypted/multizap/releases/download/v{version}/multizap-{version}-$(uname -m).AppImage && chmod +x multizap.AppImage && ./multizap.AppImage'
  macos: https://github.com/Dev-Encrypted/multizap/releases/download/v{version}/multizap-v{version}-macos-universal.dmg
  windows: https://github.com/Dev-Encrypted/multizap/releases/download/v{version}/multizap-v{version}-x86_64-pc-windows-msvc.msi
  windows_arm: https://github.com/Dev-Encrypted/multizap/releases/download/v{version}/multizap-v{version}-aarch64-pc-windows-msvc.msi
---

{::nomarkdown}
{% include multizap/home.html %}
{:/nomarkdown}
