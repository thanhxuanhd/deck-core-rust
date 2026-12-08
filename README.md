# deck-core-rust

Cross-platform display settings manager. See `docs/adr/` for the design.

Current state: read-only listing on macOS; the core contract (stable IDs,
capabilities, validated configurations, safe apply with auto-revert) runs
against a mock backend on any OS.

```sh
cargo run -p deck-cli -- list           # displays and current mode
cargo run -p deck-cli -- modes          # plus every available mode
cargo run -p deck-cli -- --mock list    # two fake displays, any OS
cargo run -p deck-app                   # settings window (mock backend for now)
cargo test
```
