# Agent Development Rules (`whatsapp-rune`)

- **Live watch-and-reload loop:** Whenever actively developing or iterating on this application, keep `rune dev --no-interactive` running as a background daemon (`IsDaemon: true`) so the user can see live UI/behavior updates on their desktop as changes are made.
- **Verification before finishing changes:** Keep `rune check --pins-only`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` green.
- **Contracts:** See [`docs/CONTRACTS.md`](docs/CONTRACTS.md) for frozen domain/bridge/storage conventions and `whatsapp-rust` / Rune API notes.
