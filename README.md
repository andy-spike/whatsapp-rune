# whatsapp-rune

A native, high-performance desktop WhatsApp client built on [Rune](https://github.com/anomalyco/rune) and Rust.

## Run

```sh
cargo run
```

## Verify (tests & headless snapshot)

```sh
cargo test
cargo run -- --snap preview.png --scene default
```

## Optional: Rune CLI live dev loop

Install the `rune` CLI pinned to the same Rune revision to enable `rune dev`, `rune check`, and `rune doctor`:

```sh
cargo install --git https://github.com/anomalyco/rune --rev 4c118ea1a8c826f4e08534c7c63dcc09cac70781 rune-cli
rune dev
```

## Rune pin

Pinned to Rune `dev` revision `4c118ea1a8c8` (`4c118ea1a8c826f4e08534c7c63dcc09cac70781`).
When bumping Rune, update `rune` (plus any optional Rune crates like `rune-kit` / `rune-notify`) and every `[patch.crates-io]` entry in `Cargo.toml` to the same revision and verify zero unused-patch warnings with `cargo check`.
