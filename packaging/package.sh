#!/bin/sh
# Builds codey and packs a release into dist/: a tarball with install.sh,
# a .deb and an .rpm. Run on the oldest distribution codey supports (CI uses
# Debian 13), since the binary needs that C library or newer.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
if [ -n "${RELEASE_TAG:-}" ] && [ "$RELEASE_TAG" != "v$version" ]; then
    echo "tag $RELEASE_TAG doesn't match Cargo.toml version $version" >&2
    exit 1
fi
cargo build --release --locked

rm -rf dist
mkdir -p dist
name=codey-$version-x86_64-linux

place() {
    root=$1
    prefix=$2
    install -Dm755 target/release/codey "$root$prefix/bin/codey"
    install -Dm644 codey.desktop "$root$prefix/share/applications/codey.desktop"
    install -Dm644 assets/icon/io.github.codey.svg "$root$prefix/share/icons/hicolor/scalable/apps/io.github.codey.svg"
    install -Dm644 assets/icon/io.github.codey-symbolic.svg "$root$prefix/share/icons/hicolor/symbolic/apps/io.github.codey-symbolic.svg"
    install -Dm644 LICENSE "$root$prefix/share/doc/codey/LICENSE"
}

place "dist/$name" ""
install -m755 packaging/install.sh "dist/$name/install.sh"
tar -C dist --owner=0 --group=0 -czf "dist/$name.tar.gz" "$name"

deb=dist/deb
place "$deb" /usr
mkdir -p "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: codey
Version: $version
Architecture: amd64
Maintainer: codey <https://github.com/rlunder/codey/issues>
Homepage: https://github.com/rlunder/codey
Section: x11
Priority: optional
Depends: libc6 (>= 2.41), libgtk-4-1 (>= 4.18), libadwaita-1-0 (>= 1.6), libvte-2.91-gtk4-0 (>= 0.76), libwebkitgtk-6.0-4 (>= 2.48), curl
Recommends: git
Suggests: ffmpeg, gh
Description: A terminal made for Claude Code
 A GTK 4 terminal where every tab is a Claude Code session, with a stage
 beside it for what Claude makes. Needs Claude Code installed.
CONTROL
dpkg-deb --root-owner-group --build "$deb" "dist/codey_${version}_amd64.deb" >/dev/null

top=$(pwd)/dist/rpm
mkdir -p "$top/SPECS" "$top/BUILDROOT"
cat > "$top/SPECS/codey.spec" <<SPEC
Name: codey
Version: $version
Release: 1
Summary: A terminal made for Claude Code
License: MIT
URL: https://github.com/rlunder/codey
AutoReqProv: no
Requires: glibc >= 2.41, gtk4 >= 4.18, libadwaita >= 1.6, vte291-gtk4 >= 0.76, webkitgtk6.0 >= 2.48, curl
Recommends: git

%description
A GTK 4 terminal where every tab is a Claude Code session, with a stage
beside it for what Claude makes. Needs Claude Code installed.

%install
mkdir -p %{buildroot}
cp -a $top/../deb/usr %{buildroot}/

%files
/usr/bin/codey
/usr/share/applications/codey.desktop
/usr/share/icons/hicolor/scalable/apps/io.github.codey.svg
/usr/share/icons/hicolor/symbolic/apps/io.github.codey-symbolic.svg
%license /usr/share/doc/codey/LICENSE
SPEC
rpmbuild --quiet -bb --define "_topdir $top" --define "_build_id_links none" "$top/SPECS/codey.spec"
cp "$top"/RPMS/x86_64/*.rpm dist/

key=$(sed -n 2p assets/release-key.pub)
[ -n "$key" ] || { echo "assets/release-key.pub has no key" >&2; exit 1; }
sed "s|@RELEASE_KEY@|$key|" packaging/codey-install.sh > dist/codey-install.sh

rm -rf "dist/$name" "$deb" "$top"
(cd dist && sha256sum -- * > SHA256SUMS)
ls -l dist
