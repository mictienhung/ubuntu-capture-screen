#!/usr/bin/env bash
# Build the app and install it for the current user. No root needed.
set -euo pipefail
cd "$(dirname "$0")"

bin="$HOME/.local/bin/capture-screen"
data="${XDG_DATA_HOME:-$HOME/.local/share}"

cargo build --release
install -Dm755 target/release/capture-screen "$bin"
install -Dm644 data/capture-screen.svg "$data/icons/hicolor/scalable/apps/capture-screen.svg"
# The desktop only looks for changed icons when this folder has a new date.
touch "$data/icons/hicolor"
# The desktop may not know ~/.local/bin, so the menu entry gets the full path.
mkdir -p "$data/applications"
sed "s|^Exec=capture-screen|Exec=\"$bin\"|" data/capture-screen.desktop \
    > "$data/applications/capture-screen.desktop"
update-desktop-database "$data/applications" 2>/dev/null || true

if ! command -v gnome-screenshot >/dev/null; then
    echo "Recommended: sudo apt install gnome-screenshot (captures without asking for permission)."
fi
echo "Installed. Press Super and type \"Capture\" to open the app."
