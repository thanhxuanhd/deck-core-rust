# deck-core-rust

Cross-platform display settings manager. See `docs/adr/` for the design.

Current state: read-only listing on macOS and Windows; the core contract (stable IDs,
capabilities, validated configurations, safe apply with auto-revert) runs
against a mock backend on any OS.

```sh
cargo run -p deck-cli -- list           # displays and current mode
cargo run -p deck-cli -- modes          # plus every available mode
cargo run -p deck-cli -- --mock list    # two fake displays, any OS
cargo run -p deck-app                   # settings window (mock backend for now)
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
