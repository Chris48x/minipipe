# minipipe

**Everything you say and hear, transcribed on your own machine. One 44 MB .exe. No cloud, no account, no subscription.**

minipipe listens to your microphone and everything playing through your speakers, cuts the audio into
speech with Silero VAD, and transcribes it locally with a quantized Zipformer. It keeps a searchable
log of the day — meetings, calls, videos, that conversation you meant to remember. The audio never
leaves the machine, because there is nowhere for it to go.

> **screenpipe's audio core, in 44 MB.** No Electron, no Postgres, no Docker, no telemetry.

---

## What it does

- **Logs both sides of every conversation.** Mic and system audio are captured as separate sources,
  so you can see what you said and what was said back.
- **Text-first.** ~2 MB of JSONL a day. Audio isn't stored unless you ask for it — flip *Store audio*
  on in Settings and you get playable wavs alongside the text.
- **Live partials.** Watch the current sentence appear as it's spoken, not 20 seconds later.
- **Searchable, exportable log.** Full-text search, day navigation, per-source filters, one-click
  JSONL export.
- **Any language, one click.** 38 recognizers from the [tinyasr models folder](https://github.com/dkaraush/tinyasr/tree/main/models)
  install straight from GitHub — French, German, Japanese, Chinese, Arabic, Russian, and 33 more.
  ~30–40 MB each, downloaded once, used offline forever after.
- **Real background app.** Tray icon, pause, autostart, and a settings page at `/settings`. No
  console window, no install wizard.

## Install

Download [`minipipe.exe`](https://github.com/Chris48x/minipipe/releases), run it. That's it — no
installer, no runtime, no dependencies. It opens `http://127.0.0.1:8421` in your browser and starts
logging.

Prefer a console window to watch the log live? Use [`minipipe-console.exe`](https://github.com/Chris48x/minipipe/releases)
instead. Same program, different subsystem.

**Requirements:** Windows 10 or 11, x86-64. About 200 MB of disk for the log plus whatever languages
you install.

### Command line

| Flag | What it does |
|---|---|
| `--data <dir>` | Where the log, settings and models live (default: next to the exe) |
| `--port <n>` | Web UI port (default 8421) |
| `--no-browser` | Don't open a browser tab |
| `--no-mic` / `--no-system` | Skip a capture source |
| `--no-autostart` | Don't add the registry Run entry |
| `--file <x.wav>` | Transcribe a file through the same pipeline, then keep serving |

That last one is handy for testing a recognizer without recording anything.

## How it works

```
   mic ──────┐
             ├─► WASAPI capture ─► Silero VAD ─► segments ─► Zipformer INT4 ─► JSONL log
  speakers ──┘        (16 kHz)      (512-sample       (1.2 s+ of        (local,
                                     chunks)           speech)          20–40× realtime)
```

Four moving parts, ~3,000 lines of Rust:

- **`capture.rs`** — WASAPI. Mic from the default (or chosen) endpoint, system audio from the
  loopback mix of the default render device. Resampled to 16 kHz mono.
- **`main.rs`** — the VAD pump and the transcription worker. Speech detection needs 2 of the last 3
  chunks hot, so a chair dropping doesn't start a segment.
- **`store.rs`** — a day-by-day JSONL log. No database to install or corrupt.
- **`web.rs`** — a hand-rolled HTTP server and a chat-style UI. No framework.

Transcription runs at **20–40× realtime** on an ordinary laptop, so it keeps up with a full day of
audio without falling behind or spiking a core.

## The models

English, Russian and Ukrainian are baked into the exe, so a fresh install works offline immediately.
Everything else is one click away in **Settings → Transcription**:

```
fr-de.tzf          32.3 MB    French, German
ja.tzf             38.8 MB    Japanese
zh.tzf             37.2 MB    Chinese
yue.tzf            39.7 MB    Cantonese
ar.tzf             31.3 MB    Arabic
en-ru-uk.tzf       33.4 MB    English, Russian, Ukrainian
...33 more
```

The list is fetched live from GitHub rather than hardcoded, because the file names aren't language
codes (`bg-sr-hr-bs-sl-mk`, `gu-bn-pa-si-or-as`) and a table here would go stale. Installing one
switches to it immediately and sets the language to match — no restart.

Built on [**tinyasr**](https://github.com/dkaraush/tinyasr) by dkaraush: INT4-quantized Zipformer,
Apache 2.0, no dependencies of its own. minipipe is the host that does the capturing, the VAD
pumping and the unzipping.

## Privacy

- Audio is processed in-process and written to a JSONL file you own. Nothing is uploaded, ever.
- The only outbound connections are to `api.github.com` and `raw.githubusercontent.com`, and only
  when you click *Install* on a language or load the model list.
- No telemetry, no crash reporting, no update phone-home. HTTPS to GitHub is verified with
  bundled Mozilla root certs.
- Delete everything by deleting the data folder.


## Build from source

See [**BUILDING.md**](BUILDING.md). Short version: `cargo build --release`, needs Rust 1.85+.

tinyasr is vendored in `tinyasr/` because the crates.io release predates `Models::load_file`.

## Credits

- [**tinyasr**](https://github.com/dkaraush/tinyasr) — dkaraush. The recognizer, the VAD bindings,
  and the models. Apache 2.0.
- [**Silero VAD**](https://github.com/snakers4/silero-vad) — voice activity detection. MIT.
- [**rustls**](https://github.com/rustls/rustls), [**ureq**](https://github.com/algesten/ureq),
  [**flate2**](https://github.com/rust-lang/flate2-rs) — HTTPS and gunzip, pinned and
  advisory-checked.




minipipe was designed, written, debugged and shipped by **Magnitude** — an assistant that runs
entirely on my rtx 3080, with no server in the middle — driven by **Qwen 35B running
locally** on my pc. No API, no cloud model, no tokens leaving the building.

Which is a little on the nose for an app whose whole pitch is that your audio never leaves your
machine: the thing that transcribed it was also local.

Roughly 3,000 lines of Rust across eight releases, built in working sessions


## Licence

Apache 2.0, matching tinyasr and the models.
