#!/bin/sh
# Builds Quill and installs it for you alone. No root needed.
#
#   ./install.sh              build and install
#   ./install.sh --build      only build
#   ./install.sh --uninstall  remove it again (your settings are kept)
set -eu
cd "$(dirname "$0")"

bin="$HOME/.local/bin"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
build="${XDG_CACHE_HOME:-$HOME/.cache}/quill-build"
app="$data/applications/quill.desktop"
icons="$data/icons/hicolor"

refresh() {
    update-desktop-database "$data/applications" >/dev/null 2>&1 || true
    gtk-update-icon-cache -q -t "$icons" >/dev/null 2>&1 || true
}

case "${1:-}" in
--uninstall)
    rm -f "$bin/quill" "$app" "$icons/scalable/apps/quill.svg" "$icons/256x256/apps/quill.png"
    rm -rf "$data/quill/shell" "$build"
    rmdir "$data/quill" 2>/dev/null || true
    refresh
    echo "Quill is gone. Your settings are still in ${XDG_CONFIG_HOME:-$HOME/.config}/quill."
    exit
    ;;
"" | --build) ;;
*)
    echo "usage: ./install.sh [--build | --uninstall]" >&2
    exit 2
    ;;
esac

PATH="$PATH:$HOME/.cargo/bin"
if ! command -v cargo >/dev/null; then
    echo "Quill needs Rust to build. Get it from https://rustup.rs and run this again." >&2
    exit 1
fi

# A copy cloned from GitHub gets its updates from wherever it was cloned.
if [ -z "${QUILL_REPO:-}" ] && [ -d .git ]; then
    case "$(git remote get-url origin 2>/dev/null || true)" in
    *github.com[/:]*) QUILL_REPO=$(git remote get-url origin | sed 's|.*github\.com[/:]||; s|\.git$||') ;;
    esac
fi
[ -n "${QUILL_REPO:-}" ] && export QUILL_REPO

# Building outside this folder keeps it clean, and the remap keeps your paths out of the program.
CARGO_TARGET_DIR="$build" CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=/build" \
    cargo build --release --locked
[ "${1:-}" = --build ] && exit

mkdir -p "$bin" "$data/applications" "$icons/scalable/apps" "$icons/256x256/apps"
# Replace the file instead of writing into it, so a running Quill is not disturbed.
cp "$build/release/quill" "$bin/quill.new"
chmod 755 "$bin/quill.new"
mv -f "$bin/quill.new" "$bin/quill"
cp assets/icon.svg "$icons/scalable/apps/quill.svg"
cp assets/icon.png "$icons/256x256/apps/quill.png"
# Launchers do not always look in ~/.local/bin.
while IFS= read -r line; do
    case "$line" in
    Exec=*) printf 'Exec="%s"\n' "$bin/quill" ;;
    *) printf '%s\n' "$line" ;;
    esac
done <packaging/quill.desktop >"$app"
refresh
echo "Done. Open Quill from your app menu, or run: $bin/quill"
