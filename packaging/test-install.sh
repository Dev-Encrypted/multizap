#!/usr/bin/env bash
# Usage: bash packaging/test-install.sh ubuntu:24.04 native-packages-output
# The compiler runs on the host so it cannot supply missing runtime libraries.
set -euo pipefail
image=${1:?Supply an Ubuntu, Debian, Fedora or openSUSE container image}
packages=$(realpath "${2:?Supply a native-packages output directory}")
case "$(uname -m)" in
  x86_64) target=linux-amd64 ;;
  aarch64) target=linux-arm64 ;;
  *) echo 'Unsupported test architecture' >&2; exit 1 ;;
esac
case "$image" in
  ubuntu:*|debian:*) format=deb installer=apt ;;
  fedora:*) format=rpm installer=dnf ;;
  opensuse/*) format=rpm installer=zypper ;;
  *) echo 'Unsupported test distribution' >&2; exit 1 ;;
esac
package_dir="$packages/packages/$target/$format"
test -d "$package_dir"
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
checks=$(mktemp -d)
trap 'rm -rf -- "$checks"' EXIT
cc -std=c99 -Wall -Wextra -Werror "$script_dir/check-runtime-libs.c" -ldl -o "$checks/check-runtime-libs"
docker run --rm \
  --volume "$package_dir:/packages:ro" \
  --volume "$checks:/checks:ro" \
  --env "FORMAT=$format" --env "INSTALLER=$installer" "$image" sh -ec '
    set -- /packages/*."$FORMAT"
    test "$#" -eq 1
    test -f "$1"
    mkdir -p /root/.config/multizap
    printf "%s\n" "preserve-existing-settings" > /root/.config/multizap/fixture
    if [ "$FORMAT" = deb ]; then
      apt-get update
      DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "$1"
      dpkg-query -W multizap
    elif [ "$INSTALLER" = zypper ]; then
      # Release packages are not signed with a key zypper knows.
      zypper --non-interactive install --no-recommends --allow-unsigned-rpm "$1"
      rpm -q multizap
    else
      dnf install -y --setopt=install_weak_deps=False "$1"
      rpm -q multizap
    fi
    multizap --version
    /checks/check-runtime-libs
    test -s /usr/share/applications/multizap.desktop
    test -s /usr/share/icons/hicolor/scalable/apps/multizap.svg
    grep -qx "Icon=multizap" /usr/share/applications/multizap.desktop
    grep -qx "StartupWMClass=multizap" /usr/share/applications/multizap.desktop
    test -s /usr/share/multizap/omarchy/multizap.json.tpl
    test -x /usr/share/multizap/omarchy/multizap-theme
    case "$INSTALLER" in
      apt) apt-get remove -y multizap ;;
      zypper) zypper --non-interactive remove multizap ;;
      *) dnf remove -y multizap ;;
    esac
    test ! -e /usr/bin/multizap
    test ! -e /usr/share/applications/multizap.desktop
    test ! -e /usr/share/icons/hicolor/scalable/apps/multizap.svg
    test ! -e /usr/share/multizap/omarchy/multizap.json.tpl
    test ! -e /usr/share/multizap/omarchy/multizap-theme
    test "$(cat /root/.config/multizap/fixture)" = preserve-existing-settings
  '
