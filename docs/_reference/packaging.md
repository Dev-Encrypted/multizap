---
title: Release packaging
description: Shared packaging automation and application-specific release definitions.
nav_order: 20
---

MultiZap keeps release asset definitions, nFPM configuration and native AUR
templates in `native-packages.yaml` and `packaging/`. Common automation comes from the pinned
[native-packages](https://github.com/crmne/native-packages) gem, installed with `gem install native-packages --version 0.16.1`.

Stable releases build the existing Linux, macOS and Windows artifacts first.
The shared packaging workflow then verifies published checksums and attaches
Linux DEB/RPM/AppImage packages and a recipe archive. Publishing to the AUR,
Homebrew or a package repository needs accounts and secrets MultiZap does not
have yet, so nothing is published there. PRs only validate recipes.

Native bundle contents, signing and installer settings remain application-specific.
See the repository's [maintainer packaging guide](https://github.com/Dev-Encrypted/multizap/blob/main/PACKAGING.md)
for commands and the shared tool's [platform coverage](https://github.com/crmne/native-packages/blob/main/docs/platforms.md)
for the boundaries.

The macOS DMG is built from the same `native-packages.yaml`. Complete Apple CI
secrets enable shared signing, notarization and ticket validation automatically
before checksums are written; without them, which is how MultiZap's releases
are built today, the DMG is not notarized and the
[download page]({{ '/download/#macos' | relative_url }}) explains how to open
it the first time. Earlier downloads retain their original signing status.
