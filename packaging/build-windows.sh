#!/usr/bin/env bash
# Builds Deck's Windows packages into dist/, from Linux or WSL:
#   deck-<version>-x86_64-windows.zip   portable: unzip anywhere and run deck-app.exe
#   deck-<version>-x64.msi              per-user installer, only with --msi
#
# The .exe files are cross-built with cargo-zigbuild (target
# x86_64-pc-windows-gnu), as in README.md. The MSI needs WiX 4 or later
# (`wix`), which runs only on Windows: under WSL the script calls wix.exe
# through interop; in CI the release workflow runs it on a Windows runner
# against dist/windows/.
#
#   packaging/build-windows.sh                 build, write the .ico, zip
#   packaging/build-windows.sh --no-build      package binaries already in target/
#   packaging/build-windows.sh --msi           also build the MSI (needs wix on PATH)
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

build=yes
msi=no
for arg in "$@"; do
    case "$arg" in
        --no-build) build=no ;;
        --msi) msi=yes ;;
        *) echo "unknown option $arg" >&2; exit 2 ;;
    esac
done

target=x86_64-pc-windows-gnu
version=$(cargo metadata --no-deps --format-version 1 |
    sed -n 's/.*"name":"deck-app","version":"\([^"]*\)".*/\1/p')
[ -n "$version" ] || { echo "cannot read the version from Cargo.toml" >&2; exit 1; }

if [ "$build" = yes ]; then
    cargo zigbuild --release --locked -p deck-app -p deck-cli --target "$target"
fi
bin="target/$target/release"
for b in deck-app.exe deck-cli.exe; do
    [ -f "$bin/$b" ] || { echo "missing $bin/$b; build first" >&2; exit 1; }
done

# dist/windows/ holds what both packages are made from; the release
# workflow hands it to the Windows runner that builds the MSI.
dist="$root/dist"
files="$dist/windows"
rm -rf "$files"
mkdir -p "$files"
cp "$bin/deck-app.exe" "$bin/deck-cli.exe" README.md "$files/"
cargo run --quiet --locked -p deck-app --example write_ico -- "$files/deck.ico" >/dev/null

name="deck-$version-x86_64-windows"
rm -f "$dist/$name.zip"
python3 - "$files" "$dist/$name.zip" "$name" <<'EOF'
import os, sys, zipfile
src, out, top = sys.argv[1:]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for f in sorted(os.listdir(src)):
        if f != "deck.ico":
            z.write(os.path.join(src, f), f"{top}/{f}")
EOF
echo "built: $dist/$name.zip"

if [ "$msi" = yes ]; then
    wix=$(command -v wix || command -v wix.exe || true)
    [ -n "$wix" ] || { echo "--msi needs WiX 4+ (wix) on PATH" >&2; exit 1; }
    # wix.exe under WSL wants Windows paths.
    winpath() { if command -v wslpath >/dev/null; then wslpath -w "$1"; else echo "$1"; fi; }
    "$wix" build "$(winpath packaging/windows/deck.wxs)" -arch x64 \
        -d "Version=$version" -d "BinDir=$(winpath "$files")" \
        -o "$(winpath "$dist/deck-$version-x64.msi")"
    echo "built: $dist/deck-$version-x64.msi"
fi
