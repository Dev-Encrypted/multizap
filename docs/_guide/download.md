---
title: Download
description: Get MultiZap for Linux, macOS, or Windows, with install instructions for each.
nav_order: 1
seo:
  title: Download for Linux, macOS, and Windows
---

{% assign v = site.multizap_version %}
{% assign name = site.release_asset_prefix %}
{% assign app = site.release_app_name %}
{% assign base = "https://github.com/Dev-Encrypted/multizap/releases/download/v" | append: v %}

The current version is **v{{ v }}**.

Every file is a direct download from the GitHub release, with its SHA-256 in
[checksums.txt]({{ base }}/checksums.txt). MultiZap has no package repository
(apt, dnf, pacman), Homebrew tap, AUR package or Flathub entry yet, so each of
these installs one release by hand. {{ app }} tells you when a new version is
out (see [Updates]({{ '/settings-and-files/#updates' | relative_url }})). Older
versions are on the [releases page](https://github.com/Dev-Encrypted/multizap/releases).

## Windows

Download and run the installer. It needs no administrator rights and adds
{{ app }} to the Start menu. Most PCs want the first one; the second is for
PCs with an ARM processor, such as Snapdragon laptops:

- [Windows installer (most PCs)]({{ base }}/{{ name }}-v{{ v }}-x86_64-pc-windows-msvc.msi)
- [Windows installer (ARM PCs)]({{ base }}/{{ name }}-v{{ v }}-aarch64-pc-windows-msvc.msi)

It may finish without a setup wizard or a completion message. Search for
{{ app }} in the Start menu to open it. Windows builds of {{ app }} are not
code signed unless the release notes say they are, so SmartScreen may warn
about an unknown publisher on first run: choose **More info**, then **Run
anyway**.

{{ app }} draws with OpenGL and needs a graphics driver with OpenGL 2.1 or
newer. The Microsoft Basic Display Adapter, some virtual machines and some
remote desktop sessions offer none, and Windows then shows a message instead
of starting {{ app }}. Install the driver from the maker of your graphics chip.

To run {{ app }} without installing it, extract a ZIP and open
`{{ name }}.exe`:

- [Windows ZIP (most PCs)]({{ base }}/{{ name }}-v{{ v }}-x86_64-pc-windows-msvc.zip)
- [Windows ZIP (ARM PCs)]({{ base }}/{{ name }}-v{{ v }}-aarch64-pc-windows-msvc.zip)

## macOS

[Download for Mac]({{ base }}/{{ name }}-v{{ v }}-macos-universal.dmg), open
it and drag **{{ app }}** to **Applications**. One app runs on both Apple
Silicon and Intel.

Apple notarizes a release only when its
[release notes](https://github.com/Dev-Encrypted/multizap/releases) say so. A
notarized release opens without changing any security setting. Any other
release is not signed with an Apple Developer ID, so macOS blocks it the first
time you open it, and you allow it once:

1. Open **{{ app }}** from Applications. macOS says it cannot verify the app;
   close the message.
2. Open **System Settings**, then **Privacy & Security**, scroll to the
   **Security** section and click **Open Anyway** next to {{ app }}. Confirm
   with your password or Touch ID, then choose **Open**.

On macOS 14 Sonoma and earlier you can skip the settings: right-click (or
Control-click) **{{ app }}** in Applications, choose **Open**, then **Open** in
the dialog. Either way macOS remembers the choice, and later launches and
updates open normally.

## Linux

{{ app }} needs glibc 2.35 and libpipewire 0.3.53 or newer: Debian 12, Ubuntu
22.10, Fedora 37 or a newer release of each. Ubuntu 22.04 has a new enough
glibc, but its PipeWire is too old.

### Debian and Ubuntu

- [DEB package (Intel and AMD, 64-bit)]({{ base }}/{{ name }}_{{ v }}_amd64.deb)
- [DEB package (ARM, 64-bit)]({{ base }}/{{ name }}_{{ v }}_arm64.deb)

```sh
sudo apt install ~/Downloads/{{ name }}_{{ v }}_amd64.deb   # or _arm64.deb
```

### Fedora and openSUSE

- [RPM package (Intel and AMD, 64-bit)]({{ base }}/{{ name }}-{{ v }}-1.x86_64.rpm)
- [RPM package (ARM, 64-bit)]({{ base }}/{{ name }}-{{ v }}-1.aarch64.rpm)

```sh
sudo dnf install ~/Downloads/{{ name }}-{{ v }}-1.x86_64.rpm      # or .aarch64.rpm
sudo zypper install ~/Downloads/{{ name }}-{{ v }}-1.x86_64.rpm   # on openSUSE
```

### Flatpak

Download the [{{ app }} Flatpak]({{ base }}/{{ name }}-v{{ v }}-x86_64.flatpak)
(x64) and install it:

```sh
flatpak install --user ~/Downloads/{{ name }}-v{{ v }}-x86_64.flatpak
```

It runs in Flatpak's sandbox. It reaches the network, sound, the camera and
microphone, the keyring and notifications, but not your files, which you
attach through the system's file picker. {{ app }} is not on Flathub.

### AppImage

- [AppImage (Intel and AMD, 64-bit)]({{ base }}/{{ name }}-{{ v }}-x86_64.AppImage)
- [AppImage (ARM, 64-bit)]({{ base }}/{{ name }}-{{ v }}-aarch64.AppImage)

Make it executable and run it. It needs FUSE; without FUSE, start it with
`--appimage-extract-and-run`. It does not update itself: download the new
file when {{ app }} says a release is out. It also suits Arch Linux and the
distributions built on it, which have no {{ app }} package.

### Other distributions

- [Linux archive (Intel and AMD, 64-bit)]({{ base }}/{{ name }}-v{{ v }}-x86_64-unknown-linux-gnu.tar.gz)
- [Linux archive (ARM, 64-bit)]({{ base }}/{{ name }}-v{{ v }}-aarch64-unknown-linux-gnu.tar.gz)

Each holds the binary, the desktop file and the icon. {{ app }} needs the
standard egui libraries, ALSA and libpipewire 0.3.53 or newer: `libglvnd`,
`libxkbcommon`, `wayland`, `libx11`, `alsa-lib` and `libpipewire` (on Debian
or Ubuntu: `libasound2t64`, `libpipewire-0.3-0t64`, `libgl1`,
`libxkbcommon0`, `libwayland-client0`). Sound goes to PipeWire, else to
PulseAudio, else to ALSA. Emoji come from the desktop's colour emoji font
when one is installed (`noto-fonts-emoji`, or `fonts-noto-color-emoji` on
Debian), else from the copy {{ app }} bundles. The file picker uses
`xdg-desktop-portal`.

### Build from source

Follow [Getting started]({{ '/getting-started/#install' | relative_url }}) for the toolchain,
libraries and commands.

### Nix

Install from the flake:

```sh
nix profile install github:Dev-Encrypted/multizap
```

NixOS configurations can add the repository as a flake input and include
`inputs.multizap.packages.${pkgs.system}.default` in
`environment.systemPackages`.

#### Home Manager

The flake's [Home Manager](https://github.com/nix-community/home-manager)
module installs {{ app }} and declares its settings:

```nix
imports = [ inputs.multizap.homeManagerModules.default ];

programs.multizap = {
  enable = true;
  settings = {
    check_for_updates = false;
    message_sound = "none";
  };
};
```

`settings` takes the keys of `settings.json` (see
[Settings & Files]({{ '/settings-and-files/' | relative_url }})). They are merged into the file on
every activation, so the window size, recent emoji, and lock verifiers the app
keeps there are left alone. A declared key that is changed in the app is reset
on the next activation. Per-account preferences such as read receipts and
notifications live in each account's own file and cannot be declared here.
Restart {{ app }} after activating: it reads the file at start, and its next
save writes back the values it already had.

Values in `settings` are copied to the Nix store, which every user on the
computer can read, so keep secrets such as proxy credentials or a GIPHY key
out of it. Either set them in the app and leave them undeclared, or name a
file for each key in `secretFiles`, for example one that sops-nix or agenix
decrypts. The module reads those files when it activates:

```nix
programs.multizap.secretFiles.proxy = config.sops.secrets.multizap-proxy.path;
```
