# shhh-gm

Google Messages helper for Shhh. Embeds [libgm](https://github.com/mautrix/gmessages) and speaks
JSON lines over stdin/stdout; see `crates/shhh-gm` for the Rust side and `docs/backend.md` for
the overview. `cargo build` builds it; `go build -o shhh-gm .` works on its own.

Licensed AGPL-3.0, like libgm.
