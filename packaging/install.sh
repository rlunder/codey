#!/bin/sh
# Installs codey from this release folder for the current user, without root.
# `./install.sh --uninstall` removes it again, as does the copy it keeps in
# ~/.local/share/codey/install.sh.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
bin=${XDG_BIN_HOME:-$HOME/.local/bin}
data=${XDG_DATA_HOME:-$HOME/.local/share}
apps=$data/applications
icons=$data/icons/hicolor
marker=$data/codey/release-install

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin/codey" "$bin/codey.old" "$apps/codey.desktop" "$marker" "$data/codey/install.sh" \
        "$icons/scalable/apps/io.github.codey.svg" "$icons/symbolic/apps/io.github.codey-symbolic.svg"
    echo "codey removed from $bin (your tabs and settings in ~/.local/state/codey and ~/.config/codey are kept)"
    exit 0
fi

mkdir -p "$bin" "$apps" "$icons/scalable/apps" "$icons/symbolic/apps" "$(dirname "$marker")"
if [ -f "$bin/codey" ]; then
    cp -p "$bin/codey" "$bin/codey.old"
fi
cp "$here/bin/codey" "$bin/.codey.new"
chmod 755 "$bin/.codey.new"
mv -f "$bin/.codey.new" "$bin/codey"
sed "s|^Exec=codey|Exec=$bin/codey|" "$here/share/applications/codey.desktop" > "$apps/codey.desktop"
cp "$here/share/icons/hicolor/scalable/apps/io.github.codey.svg" "$icons/scalable/apps/"
cp "$here/share/icons/hicolor/symbolic/apps/io.github.codey-symbolic.svg" "$icons/symbolic/apps/"
printf '%s\n' "$bin/codey" > "$marker"
[ "$here/install.sh" -ef "$data/codey/install.sh" ] || cp "$here/install.sh" "$data/codey/install.sh"
command -v update-desktop-database >/dev/null && update-desktop-database -q "$apps" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$icons" 2>/dev/null || true

echo "codey $("$bin/codey" --version | cut -d' ' -f2) installed in $bin/codey; start it from your app grid or with \`codey\`."
case ":$PATH:" in
    *":$bin:"*) ;;
    *) echo "Note: $bin is not on your PATH, so the \`codey\` command (and the GNOME Shell extension) won't find it until you add it." ;;
esac
