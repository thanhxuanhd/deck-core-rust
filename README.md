# deck-core-rust

Cross-platform display settings manager. See `docs/adr/` for the design.

Current state: read-only listing on macOS.

```sh
cargo run -p deck-cli -- list    # displays and current mode
cargo run -p deck-cli -- modes   # plus every available mode
cargo test
```
