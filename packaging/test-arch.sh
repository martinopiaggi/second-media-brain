#!/usr/bin/env bash
# Install a built package on a clean Arch Linux and check that it runs. Changes the system: run it as root in a fresh
# container, from the repository root.
#
#   bash packaging/test-arch.sh target/installer/second-media-brain-*.pkg.tar.zst
set -euo pipefail
cd "$(dirname "$0")/.."

# The package's own dependencies are all that is added, so a missing one shows up here.
pacman -Syu --noconfirm
pacman -U --noconfirm "$1"

if ldd /usr/bin/second-media-brain | grep 'not found'; then
    echo 'The package misses a library dependency.' >&2
    exit 1
fi
command -v xdg-open ffmpeg
# A portal with a file chooser: the app's file and folder dialogs come from it.
grep -l 'org.freedesktop.impl.portal.FileChooser' /usr/share/xdg-desktop-portal/portals/*.portal
test -f /usr/share/applications/second-media-brain.desktop
test -s /usr/share/licenses/second-media-brain/NOTICE.txt
[[ $(<LICENSE) == "$(< /usr/share/licenses/second-media-brain/LICENSE)" ]]
second-media-brain docs/library-format/example --check | grep '^catalog: 3 items '
