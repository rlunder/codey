#!/bin/sh
# Installs the latest codey release for the current user, without root:
#   curl -fsSL https://github.com/rlunder/codey/releases/latest/download/codey-install.sh | sh
# Everything runs from main, at the end, so a download cut short runs nothing.
set -eu

repo=rlunder/codey
release_key='@RELEASE_KEY@'

say() { printf '%s\n' "$*"; }
fail() { printf 'codey-install: %s\n' "$*" >&2; exit 1; }

missing_libraries() {
    if command -v apt-get >/dev/null; then
        say "  sudo apt install libgtk-4-1 libadwaita-1-0 libvte-2.91-gtk4-0 libwebkitgtk-6.0-4"
    elif command -v dnf >/dev/null; then
        say "  sudo dnf install gtk4 libadwaita vte291-gtk4 webkitgtk6.0"
    else
        say "  GTK 4.18, libadwaita 1.6, VTE 0.76 for GTK 4 and WebKitGTK 6.0 2.48 or newer; missing now:"
        printf '%s\n' "$1" | sed 's/^[[:space:]]*/    /'
    fi
}

main() {
    [ "$(uname -s)" = Linux ] || fail "codey runs on Linux only"
    [ "$(uname -m)" = x86_64 ] || fail "there are only x86_64 builds of codey so far"
    for tool in curl tar sha256sum; do
        command -v "$tool" >/dev/null || fail "needs $tool"
    done

    latest=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$repo/releases/latest") \
        || fail "couldn't reach GitHub"
    tag=${latest##*/}
    case $tag in
        v[0-9]*) ;;
        *) fail "couldn't find the latest release (got $latest)" ;;
    esac
    version=${tag#v}
    name=codey-$version-x86_64-linux
    url=https://github.com/$repo/releases/download/$tag

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    say "Downloading codey $version…"
    for f in "$name.tar.gz" "$name.tar.gz.minisig" SHA256SUMS; do
        curl -fsSL --proto =https -o "$tmp/$f" "$url/$f" || fail "couldn't download $f"
    done

    (cd "$tmp" && grep " $name.tar.gz\$" SHA256SUMS | sha256sum -c --status) \
        || fail "the download doesn't match its checksum"
    if command -v minisign >/dev/null; then
        out=$(minisign -V -P "$release_key" -m "$tmp/$name.tar.gz" -x "$tmp/$name.tar.gz.minisig") \
            || fail "the download's signature doesn't check out"
        case $out in
            *"Trusted comment: codey $tag $name.tar.gz"*) say "Signature checked." ;;
            *) fail "the signature wasn't made for codey $version" ;;
        esac
    else
        say "Checksum checked (install minisign to check the signature too)."
    fi

    tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
    gaps=$(ldd "$tmp/$name/bin/codey" 2>&1 | grep 'not found' || true)
    if [ -n "$gaps" ]; then
        case $gaps in
            *GLIBC_*) fail "codey needs a newer system (Debian 13, Ubuntu 25.04, Fedora 42 or later)" ;;
        esac
        say "codey needs some libraries that aren't installed. Install them, then run this again:"
        missing_libraries "$gaps"
        exit 1
    fi

    sh "$tmp/$name/install.sh"
    command -v claude >/dev/null || say "codey runs Claude Code, which isn't on your PATH yet: https://docs.claude.com/en/docs/claude-code"
}

main "$@"
