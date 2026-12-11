#!/usr/bin/env bash
# Builds Deck's Linux packages into dist/:
#   deck_<version>_amd64.deb            Debian, Ubuntu and derivatives
#   deck-<version>-x86_64-linux.tar.gz  any distribution: unpack into /usr/local or ~/.local
#
# The binaries are built with cargo-zigbuild against glibc 2.31 (Debian 11,
# Ubuntu 20.04 and later), so a build on a newer machine still runs on older
# ones. Needs cargo-zigbuild and zig on PATH, and dpkg-deb for the .deb.
#
#   packaging/build-linux.sh            build, then package
#   packaging/build-linux.sh --no-build package binaries already in target/
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

target=x86_64-unknown-linux-gnu
glibc=2.31
version=$(cargo metadata --no-deps --format-version 1 |
    sed -n 's/.*"name":"deck-app","version":"\([^"]*\)".*/\1/p')
[ -n "$version" ] || { echo "cannot read the version from Cargo.toml" >&2; exit 1; }

if [ "${1:-}" != "--no-build" ]; then
    cargo zigbuild --release --locked -p deck-app -p deck-cli --target "$target.$glibc"
fi
bin="target/$target/release"
for b in deck-app deck-cli; do
    [ -x "$bin/$b" ] || { echo "missing $bin/$b; build first" >&2; exit 1; }
done

dist="$root/dist"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$dist"

# One tree, shared by both packages: what lands under the install prefix.
tree="$stage/tree"
install -Dm755 "$bin/deck-app" "$tree/bin/deck-app"
install -Dm755 "$bin/deck-cli" "$tree/bin/deck-cli"
install -Dm644 packaging/linux/deck-app.desktop "$tree/share/applications/deck-app.desktop"
install -Dm644 packaging/linux/deck.svg "$tree/share/icons/hicolor/scalable/apps/deck.svg"
install -Dm644 README.md "$tree/share/doc/deck/README.md"

# Tarball: a top folder named after the release, holding bin/ and share/.
name="deck-$version-x86_64-linux"
cp -a "$tree" "$stage/$name"
tar -C "$stage" --owner=0 --group=0 -czf "$dist/$name.tar.gz" "$name"

# Debian package: the same tree under /usr.
deb="$stage/deb"
mkdir -p "$deb/usr" "$deb/DEBIAN"
cp -a "$tree/." "$deb/usr/"
size=$(du -sk "$deb/usr" | cut -f1)
# The app opens its display libraries at run time (Wayland or X11, EGL), so
# dpkg cannot see them in the binary: they are listed here.
cat >"$deb/DEBIAN/control" <<EOF
Package: deck
Version: $version
Architecture: amd64
Maintainer: Deck developers <deck@example.invalid>
Installed-Size: $size
Section: x11
Priority: optional
Depends: libc6 (>= $glibc), libxkbcommon0, libegl1, libwayland-client0 | libx11-6
Recommends: libwayland-cursor0, libwayland-egl1, libx11-xcb1, libxcursor1, libxrandr2, libxi6, libxkbcommon-x11-0, colord
Description: display settings manager
 Change resolution, refresh rate, scale, rotation and colour profile of each
 display, with an automatic revert if a change is not confirmed, and save
 layouts to restore later. Works with GNOME (Wayland or X11) and other X11
 desktops. Includes the deck-app window and the deck-cli command.
EOF
dpkg-deb --root-owner-group -Zxz --build "$deb" "$dist/deck_${version}_amd64.deb" >/dev/null

echo "built:"
ls -l "$dist/$name.tar.gz" "$dist/deck_${version}_amd64.deb"
