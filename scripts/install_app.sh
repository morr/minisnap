#!/bin/bash
# Install the minisnap .app bundle into /Applications so Spotlight and
# Launch Services can find and launch it.
#
# Usage:
#   scripts/install_app.sh              build the release bundle, then install
#   scripts/install_app.sh --no-build   install the bundle already in target/release
#   scripts/install_app.sh --uninstall  remove the bundle from /Applications
#
# Fallback: when /Applications is not writable, installs into ~/Applications
# instead — Spotlight indexes both.
set -euo pipefail
cd "$(dirname "$0")/.."

APP_NAME="minisnap.app"
BUNDLE_ID="app.minisnap.minisnap"
SOURCE="target/release/$APP_NAME"
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"

running_from() {
	# pids of minisnap processes whose executable lives under the given path
	ps -axo pid=,comm= | awk -v prefix="$1" '$2 ~ "^" prefix {print $1}'
}

if [ "${1:-}" = "--uninstall" ]; then
	for dir in /Applications "$HOME/Applications"; do
		target="$dir/$APP_NAME"
		[ -d "$target" ] || continue
		pids=$(running_from "$target" || true)
		if [ -n "$pids" ]; then
			echo "error: minisnap is running from $target (pid: $pids); quit it first" >&2
			exit 1
		fi
		rm -rf "$target"
		"$LSREGISTER" -u "$target" 2>/dev/null || true
		echo "Removed $target"
	done
	exit 0
fi

if [ "${1:-}" = "--no-build" ]; then
	[ -d "$SOURCE" ] || { echo "error: $SOURCE not found; run scripts/build_app.sh release" >&2; exit 1; }
else
	scripts/build_app.sh release
fi

DEST_DIR="/Applications"
if [ ! -w "$DEST_DIR" ]; then
	DEST_DIR="$HOME/Applications"
	mkdir -p "$DEST_DIR"
	echo "warning: /Applications is not writable, installing into $DEST_DIR" >&2
fi
DEST="$DEST_DIR/$APP_NAME"

pids=$(running_from "$DEST" || true)
if [ -n "$pids" ]; then
	echo "error: minisnap is running from $DEST (pid: $pids); quit it first" >&2
	exit 1
fi

rm -rf "$DEST"
# ditto keeps the bundle metadata and signature intact, unlike cp -R
ditto "$SOURCE" "$DEST"
xattr -dr com.apple.quarantine "$DEST" 2>/dev/null || true

# Register with Launch Services right away instead of waiting for Spotlight
# to notice the new bundle.
"$LSREGISTER" -f "$DEST"

echo "Installed $DEST"
echo "Launch with: open -a $DEST_DIR/$APP_NAME  (or Spotlight: minisnap)"
