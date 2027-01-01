# Building from source

minipipe is a normal Cargo project. Clone it and build; there is nothing else to fetch or configure.

```bash
git clone https://github.com/Chris48x/minipipe
cd minipipe
cargo build --release
```

The binary lands at `target/release/minipipe`.

## What's in the tree

```
Cargo.toml / Cargo.lock   pinned dependencies (see below)
src/                      ~3,000 lines of Rust
web/index.html            the log page      ─┐ baked into the exe with
web/settings.html         the settings page ─┘ include_str!
models/en-ru-uk.tzf       the embedded recognizer (38 MB)  ─┐ baked in with
models/silero_vad.onnx    the embedded VAD (2.2 MB)        ─┘ include_bytes!
tinyasr/                  vendored recognizer library (see below)
```

The two `models/` files are required, not optional: `main.rs` pulls them in with `include_bytes!`, so
the build fails without them. That's also why the exe is self-contained — the recognizer and the VAD
are inside it, and other languages download at runtime from Settings → Transcription.

## tinyasr is vendored

`Cargo.toml` points at a sibling directory:

```toml
tinyasr = { path = "tinyasr" }
```

That's deliberate. tinyasr is published on crates.io, but the published `0.1.0` predates
`Models::load_file`, which minipipe needs to load a downloaded recognizer without holding the whole
file in RAM. Rather than depend on a stale release or track an unreposed commit, the library is
vendored here: `tinyasr/src`, `tinyasr/include`, its `Cargo.toml`, README and LICENSE. It has no
dependencies of its own, so this costs about 800 KB and nothing else.

If you'd rather track upstream, replace the vendored copy with a git dependency:

```toml
tinyasr = { git = "https://github.com/dkaraush/tinyasr" }
```

## Toolchain

Rust 1.85 or newer. tinyasr uses edition 2024; minipipe itself is edition 2021, but the 2024 edition
needs a recent compiler either way.

## Cross-compiling to Windows

The Windows build is what ships, and it's a static binary — no DLLs, no runtime to install:

```bash
rustup target add x86_64-pc-windows-gnu

# GUI build (no console window)
RUSTFLAGS="-C target-feature=+crt-static --cfg minipipe_gui" \
  cargo build --release --target x86_64-pc-windows-gnu

# Console build (live log lines in a window — useful when debugging)
RUSTFLAGS="-C target-feature=+crt-static" \
  cargo build --release --target x86_64-pc-windows-gnu
```

Both produce `target/x86_64-pc-windows-gnu/release/minipipe.exe`, about 44 MB. The `minipipe_gui` cfg
just selects the `windows_subsystem = "windows"` attribute in `main.rs`.

## Dependencies

Seven direct dependencies, all pinned in `Cargo.lock`:

| crate | why |
|---|---|
| `windows 0.101` | WASAPI capture, device enumeration, tray icon, autostart registry key |
| `tinyasr` (vendored) | the recognizer and VAD bindings |
| `ureq 3.6.1` | HTTPS to GitHub for the language installer |
| `rustls 0.23` | TLS, using the `ring` provider |
| `flate2 1.2.0` | gunzip the downloaded `.tzf.gz` models |
| `serde_json` | parsing GitHub's API response |

Two notes on that list:

**ureq is built with `rustls-no-provider`.** Its default `rustls` feature pulls in `aws-lc-rs`, which
wants cmake and nasm to build a static Windows binary. Using `ring` instead keeps the build plain, at
the cost of installing the crypto provider by hand in `main()`:

```rust
let _ = rustls::crypto::ring::default_provider().install_default();
```

Without that line every TLS request fails with *"No CryptoProvider for Rustls"* — including the model
list coming back empty, which looks like a network problem but isn't.

**`windows` is only compiled on Windows.** Building on Linux or macOS produces an
"unused dependency `windows`" warning. That's expected; ignore it.

## Running the tests

```bash
cargo test --release
```

Two unit tests: echo detection against real transcript pairs, and a JSONL round-trip covering quotes
and newlines.
