#!/usr/bin/env bash
# Builds OpenBoard and installs it for the current user:
#   ~/.local/bin/openboard-app   the app
#   ~/.local/bin/openboard       the agent command and MCP server
#   a launcher entry and icon under ~/.local/share
# ./install.sh --uninstall removes them again (your data stays).
set -euo pipefail
cd "$(dirname "$0")"

BIN="${HOME}/.local/bin"
SHARE="${XDG_DATA_HOME:-$HOME/.local/share}"

if [[ "${1:-}" == "--uninstall" ]]; then
    rm -f "$BIN/openboard-app" "$BIN/openboard" "$SHARE/applications/openboard.desktop" \
          "$SHARE/icons/hicolor/scalable/apps/openboard.svg"
    echo "Removed OpenBoard. Your data is still in $SHARE/OpenBoard."
    exit 0
fi

cargo build --release --bins
install -Dm755 target/release/openboard-app "$BIN/openboard-app"
install -Dm755 target/release/openboard "$BIN/openboard"
install -Dm644 packaging/openboard.desktop "$SHARE/applications/openboard.desktop"
install -Dm644 packaging/openboard.svg "$SHARE/icons/hicolor/scalable/apps/openboard.svg"
command -v update-desktop-database >/dev/null && update-desktop-database "$SHARE/applications" || true

echo "Installed. Open OpenBoard from your launcher, or run: openboard-app"
case ":$PATH:" in *":$BIN:"*) ;; *) echo "Note: add $BIN to your PATH to run it from a terminal." ;; esac
