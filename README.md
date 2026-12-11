# deck-core-rust

Cross-platform display settings manager. See `docs/adr/` for the design.

Current state: listing on macOS, Windows and Linux (GNOME through Mutter,
other X11 desktops through RandR); on Windows and Linux, resolution, refresh
rate, rotation, scale and colour profile can also be changed where the OS
allows, with auto-revert. Linux changes are tested against fake services only. The core contract (stable IDs,
capabilities, validated configurations, safe apply with auto-revert) runs
against a mock backend on any OS.

```sh
cargo run -p deck-cli -- list           # displays and current mode
cargo run -p deck-cli -- modes          # plus every available mode
cargo run -p deck-cli -- --mock list    # two fake displays, any OS
cargo run -p deck-cli -- set 2 --res 2560x1440 --hz 144   # Windows; reverts in 15 s unless you type y
cargo run -p deck-app                   # settings window (add -- --mock for fake displays)
cargo test
```

## Building for Windows from WSL

No Windows toolchain is needed: cross-build with
[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) and run the
`.exe` through WSL interop, which reads the real monitors.

```sh
rustup target add x86_64-pc-windows-gnu
cargo install cargo-zigbuild    # also needs `zig` on PATH
cargo zigbuild -p deck-cli --target x86_64-pc-windows-gnu
./target/x86_64-pc-windows-gnu/debug/deck-cli.exe modes
```

## Packages

`packaging/` builds the release packages into `dist/` (also run by
`.github/workflows/release.yml` on a `v*` tag). Both scripts need
cargo-zigbuild and `zig`, as above.

```sh
packaging/build-linux.sh          # .deb and .tar.gz, built against glibc 2.31
packaging/build-windows.sh        # portable .zip of deck-app.exe and deck-cli.exe
packaging/build-windows.sh --msi  # also the per-user MSI; needs WiX 4+ (`wix`)
```
