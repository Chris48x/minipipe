# Releases

What shipped, and — more usefully — what has actually been *confirmed working*.

Every release lists its verification status. "Built" means it compiles and passes `cargo test`.
"Confirmed" means Chris ran it on his own Windows machine and reported the behaviour back. Those
are not the same thing, and conflating them is how v2.7 shipped a bug that silently discarded all
system audio.

## Verification levels

| Level | Meaning |
|---|---|
| Built | compiles (native + `x86_64-pc-windows-gnu`), `cargo test --release` passes |
| Smoke | ran on Windows, started, captured, logged |
| Confirmed | specific behaviour observed and reported by Chris on real hardware |
| Untested | never run on Windows at all |

---

## v3.1.1 — built, not yet run on Windows

**Status: Built.** tinyasr bumped to **0.2.0**. `cargo test --release` 8/8, Linux file-ingest smoke
test clean (3.8 s and 20.6 s segments, 0.06 s / 0.34 s decode = 60–64x realtime, up from ~55x on the
same clip), web UI served. Both Windows exes cross-compiled with the shipping flags (GUI subsystem 2,
console subsystem 3), 44,579,328 bytes each. Nothing here has been run on Windows.

**tinyasr `c2e03f26` -> `1aeee838` ("version 0.2.0", 2027-01-02).** 111 commits, 31 files. Reviewed
before taking it: still Apache-2.0, still **zero dependencies**, still `#![deny(unsafe_code)]`, and
still no `build.rs` - the properties that made vendoring it cheap are unchanged. The new code is
`src/tpnc.rs` (2,393 lines, the paragraph/punctuation-restoration model) plus substantial work in
kernels, model, session, context, tinypar and text. `tinyasr::version()` is now 11.

The vendored copy at `tinyasr/` is byte-identical to the upstream tree at that commit (`diff -rq`
over `src/` and `include/`, plus `Cargo.toml` and `LICENSE`).

**No code changes were needed.** The API minipipe uses - `Models::load`/`load_file`,
`Models::set_threads`, `Transcription::new`/`push`/`finish`, `Vad::from_onnx`/`chunk` - is unchanged,
so this is a pure dependency bump.

**Model downloads re-pinned to `1aeee838`.** The recognizer list in Settings is fetched from the repo
at a pinned commit; that pin moved with the library so downloads match the vendored version. Upstream
now ships `tinypar.tpar.gz` (714 KB, the paragraph model) and `tinylid.bin.gz` alongside the 40
recognizers; the listing filter already allowed `.tpar.gz` and skips `tinylid`, which minipipe doesn't
use.

**The embedded model is unchanged, deliberately.** Upstream 0.2.0 introduces a model-version rule
(`models.json`: each model file declares the minimum `tinyasr::version()` it needs). The baked-in
`en-ru-uk.tzf` is model v10, which stays valid at library v11, and its bytes are byte-identical to
what the repo serves at both commits (sha256 `78ab8bfd...`). Upstream also added `en.tzf` (v11,
English-only regional variants) - a larger file and no Russian/Ukrainian, so it isn't a drop-in for
the default. Install it from Settings if you want it.

## v3.1 — untested on Windows

**Status: Built.** `cargo test --release` 8/8, jsdom UI harness 56/56, both Windows exes
cross-compiled with the shipping flags (GUI subsystem 2, console subsystem 3). Nothing here has been
run on Windows.

Seven fixes, all reported from outside the codebase and verified against the source before being
touched.

**The repository did not build from a clean clone.** `Cargo.toml` declared `path = "../tinyasr"` while
the crate is vendored at `tinyasr/` inside the repo. Anyone cloning got `no matching package named
tinyasr found` and could not compile. Now `path = "tinyasr"`, verified by building a fresh checkout.

**The local HTTP API accepted mutations over GET, with no origin checking.** `/api/pause`,
`/api/prune`, `/api/delete_audio` and `/api/test` all changed state on a plain GET, and nothing
validated `Host` or `Origin` — so any page open in a browser could pause logging, prune recordings or
delete every wav without a click. Binding to localhost only restricts who can connect, not which
origin is asking. Added `Host` validation against rebinding (`127.0.0.1`, `localhost`, `[::1]`, any
port), `Origin` validation against cross-site reads, and POST-only for the four mutations. The UI
sends POST. Confirmed against a running server: unknown `Host` rejected, foreign `Origin` rejected,
`GET /api/pause` → `use POST`, `POST` succeeds, normal page loads unaffected.

**`minipipe.log` wrote the full transcript of every utterance.** It duplicated the JSONL and left the
day's conversation in plaintext next to the audio it belongs to. Now metadata only — duration, decode
time, word count. `--verbose-log` restores the text.

**The transcription queue was unbounded.** Each segment holds its own PCM, roughly 7.7 MB per 120
seconds of audio, so a slow disk or a long session grew without limit. Capped at 900 seconds of queued
audio; the oldest is dropped and logged past that. The backlog is now reported as `backlog_s` in
`/api/status` and shown on the settings page.

**Model downloads came from a mutable branch with no integrity check.** `raw.githubusercontent.com` at
`main`, no checksum, and no limit on decompressed size. Pinned to commit `c2e03f26`, capped at 256 MB
unzipped, and a `.sha256` is written beside each installed model. SHA-256 is implemented in-tree rather
than pulling a crypto dependency for one function, and is tested against FIPS vectors including the
56-byte extra-padding-block case.

**Deleted audio reappeared after restart.** `delete_all_audio` cleared the file reference in memory but
never rewrote the JSONL, so the next launch read the old `"file"` value back and offered audio that no
longer existed. Both `delete_all_audio` and `prune` now rewrite the affected day files. This one was
not in the original report — `prune` had the same defect. A test deletes audio, reopens the store from
disk, and asserts the reference is gone.

**`parse_entry` was a hand-rolled JSON parser** despite `serde_json` already being a dependency.
Replaced; the previous version mis-handled escaped quotes. Added malformed-input coverage for empty
lines, truncated objects, non-string fields, and partial entries.

**Unchanged:** the UI has still never been rendered in a real browser. jsdom cannot do canvas, so the
four scenes are proven not to break the page and nothing more.

## v3.0 — confirmed on Windows

**Status: Confirmed.** Chris ran it on his own machine for ~7.5 hours across five restarts
(13:31–21:00) and reported it working flawlessly. 396 segments logged, 45 minutes of audio decoded,
no errors, no crashes, no stalls in the log.

**What the log actually proves**, from `minipipe.log`:

- **Background mode works, both ways.** Toggling it logs `decoder threads now 2 (background mode on)`
  and `now 16 (background mode off)` **without a restart**, which was the point of the v2.10 change.
  It's also honoured at startup: across five launches the thread count matched the saved `bg` flag
  every single time (bg on → 2, off → 16).
- **Device names resolve.** `capture[mic]: Microphone (Maono AU-PM401)` and
  `capture[system]: Speakers (Realtek(R) Audio)` — the v2.8 friendly-name fix holds.
- **Decode speed** measured from Chris's own log: 175 system segments, 41.4 min of audio in 60.1s of
  decode (**41.3× realtime**); 61 mic segments, 3.7 min in 7.4s (**29.6×**). That's with beam 8 and
  live partials on, so background mode's 2-thread cap is not costing much.
- Music skip fired 9 times, echo dedupe twice (`dropped as echo of [mic] at +-32s`), VAD correctly
  rejected 149 short non-speech segments.

**Bug fixed while reading that log.** A 24.2s segment was logged as
`skipped as music (flatness 1.000)`. `mean_flatness` returned `1.0` when no frame cleared the energy
gate — i.e. effectively silence — and 1.0 sits above the music gate, so quiet audio was silently
discarded as music. It now returns `0.0`. Two tests added: silent audio must stay below the gate, and
a pure 440 Hz tone must read as more tonal than white noise.

Also corrected a comment that had the flatness direction backwards. `music.rs` claimed music is *low*
flatness and speech high; the code and Chris's log both show the opposite — speech is harmonic and
scores ~0.001–0.02, music with percussion and broadband mixing scores ~0.05–0.2. The dead `MUSIC_MAX`
constant that disagreed with the actual gate is now `MUSIC_MIN` and is what the caller uses.

**Version string.** `Cargo.toml` was still `0.1.0`, so the banner read "minipipe 0.1.0" through the
whole v2.x line. Now `3.0.0`.

**Still unconfirmed:** the UI has never been seen in a real browser. Chris's screenshot showed the
day-grouping bug and the fixed 920px measure, and both are fixed, but the glass panels, the eight
themes and the four canvas scenes are verified only by jsdom — which cannot render. Treat the visual
result as Chris's next screenshot, not as confirmed.

## v2.10 — untested

**Status: Built.** `cargo test --release` 3/3, Windows GUI + console exes cross-compiled with the
shipping flags. Never run on Windows. Both pages have been driven headlessly in jsdom, which is not
a browser and catches far less than a real one would.

**Background mode.** Settings gained `bg` and `bg_threads` (default 2). When on, the effective
beam/live/thread values are derived by `eff_beam()`/`eff_live()`/`eff_threads()` instead of the
configured ones. Your own `beam`, `live` and `threads` are left untouched in settings.json, so
turning the toggle off restores exactly what you had.

This fixes the CPU spike. `threads: 0` means "use every core" — your machine reported 16 — and
`Models::set_threads` builds one global pool, so a batch of finished segments would burst across all
16 at once. Background mode caps that at 2. Decoding is cheap (3.6% of a single core across 192
minutes of audio), so the cap costs essentially nothing in latency. Toggling the setting re-applies
the thread pool immediately, no restart.

The accuracy cost of the lower beam is **unmeasured**. Segments transcribe fine at beam 1 in your
log, but that is not the same as "identical". No number is quoted here on purpose.

**UI rebuilt on Alpine.js 3.17.6** (vendored at `web/alpine.min.js`, sha512 verified against the npm
registry; 0 OSV advisories for alpinejs itself). Both pages now share one `app.css` design system and
one `app.js` of Alpine components registered on `alpine:init` — `logPage` and `settingsPage` — so
there is no hand-rolled DOM code left in the pages and the two can't drift apart. Everything is
served from the binary via `include_bytes!` (`/app.css`, `/app.js`, `/theme.js`, `/alpine.js`), so
the UI works with no network.

**Eight themes**: Tokyo Night (new default), Rosé Pine, Gruvbox, Ayu Mirage, Light, Nord, Solarized,
High contrast. They are not just recolours — each gets its own character: High contrast drops the
blur and shadows for hard edges and thicker source rails, Nord and Solarized tighten the corners,
Light leans on shadow instead of border, Rosé Pine is rounder and airier. The palette list lives once in `web/theme.js`, which both pages load in `<head>` to
apply the stored theme before first paint; `app.js` and the picker's `<option>`s read from it rather
than hardcoding copies.

**Background scenes** (`web/scenes.js`, ~8 KB): *Embers*, *Matrix*, *Sunset* and *Aurora*, drawn on a
fixed `<canvas>` behind the content. Canvas 2D, no dependencies — deliberately not three.js, which is
~600 KB minified for effects 2D handles in 200 lines. Scenes pause when the tab is hidden, honour
`prefers-reduced-motion`, cap devicePixelRatio at 2, and degrade to nothing if `getContext` fails.
The palette follows the active theme via CSS custom properties, and panels get a semi-transparent
lift per scene so text keeps its contrast. The whole UI, Alpine included, is 110 KB.

The log page now renders entries with `x-for` keyed on `t|src|text.length`, so an 8-second poll
patches individual cards instead of rebuilding up to 1000 of them and re-binding every copy button.
Two things that were wrong and are now right: `x-data` sat on `<header>` while the list lived in
`<main>`, outside that scope, so nothing rendered (it is on `<body>` now); and the theme list was
copy-pasted across three files, which is how a picker ends up disagreeing with the CSS.

The level meters deliberately stay outside Alpine. They update 4×/s; putting them in would
re-render the whole tree that often, so they are written straight to `style.width` on a plain
`setInterval`.

**Day grouping bug (found from Chris's screenshot).** The feed rendered every day label first and
then every card, so TODAY and YESTERDAY appeared stacked with nothing between them and all the
entries sat below both. Entries are now grouped per day, each label directly above its own cards.
Live partials are attached to the "Today" group rather than floating above every separator — with a
narrow range like "Last hour" and nothing finished yet, they used to strand themselves in between.
Two further bugs surfaced while fixing it: the group `:key` still pointed at the old `g.day`
property, so every group keyed as `undefined` and Alpine dropped all but one; and the sticky flag
tested `!g.live`, which is always false for an array.

**Layout.** The page was a fixed 920px measure — on a 1920px screen that left roughly a third of the
window empty. It's now `clamp(920px, 86vw, 1680px)` with fluid padding.

**Scenes.** The sunset's sun was a huge grey disc that read as a stain behind the text; it's smaller,
lower, with a proper gradient falloff and a reflection column. Panels no longer use flat translucency
(which just let the artwork smear through the words) — they're near-opaque glass with a blur, and the
canvas behind is dimmed. Cards are also tighter: less padding, smaller tag pills.

**Polish pass.** System audio was gold in all eight themes; it's now each palette's own orange or
coral (Tokyo `#ff9e6b`, Gruvbox `#fe8019`, Solarized `#cb4b16`, Nord `#d08770`, …), and the search
highlight derives from `--acc` via `color-mix()` instead of being a stray gold everywhere. Motion is
real now: staggered card entrance (capped at twelve so a 1000-card list doesn't take a second to
settle), lift-on-hover, springy chip press, animated toast, and `prefers-reduced-motion` respected
throughout. The 19 one-off inline `style=` attributes are gone, replaced by layout utilities.

**Verification of the UI** is jsdom, not a browser: 56 assertions across both pages — card/day-sep/
chip/audio rendering, live partials, search highlighting, theme persistence, all eight themes
applying, settings panels and diagnostics. That catches structural breakage and reactive wiring, but
not layout, `color-mix()` support, canvas rendering (jsdom has no canvas at all, so the scenes are
only verified to not break anything), or how any of it actually looks. Treat the visual result as
unconfirmed until you've seen it.

**Not confirmed:** anything visual in a real browser, the thread cap actually bounding a burst on
your machine, and French (`fr-de`) decoding, which still loads and activates but has never been
seen to transcribe.

---

## v2.9 — background mode, device pickers removed

**Status: Ran on Windows (Chris, 2027-01-01). Details of what he observed are not recorded here yet —
see the note below.**

### Added
- **Background mode** (`bg` setting, checkbox in Settings → Transcription, toggle in the tray menu).
  Forces live partials off and beam width to 1. It's a modifier, not a replacement: your own `beam`
  and `live` values are untouched, so switching it off restores exactly what was there before.

  Why: measured from Chris's own log (192 min of audio across several sessions), full-text decode
  was only **3.6% of one core** — the real cost was **live partials**, which re-decode the newest
  12 s every 2 s and never appear in the log. They accounted for **5,517 partial decodes covering
  1,103 min of audio**, i.e. **69% of all decode CPU**. Separately, beam 1 measured **3.7× faster**
  than beam 8 on his machine (71× vs 19× realtime). Together: ~22.5 min of decode work → ~1.9 min,
  roughly **1% of one core**.

  Not measured: the accuracy cost of beam 1 vs beam 8. His log shows beam-1 segments transcribing
  fine, but "fine" is not "identical". Don't assume they're equivalent.

### Removed
- **Per-device selection** (the `mic_dev` / `sys_dev` dropdowns and the "Refresh devices" button).
  minipipe now always uses the Windows default device for each source; change defaults in the sound
  panel and it follows.

  This was broken, not merely redundant. The friendly-name lookup called
  `IMMDevice::Activate::<IPropertyStore>`, but `Activate` QIs the device for an *audio client*
  interface (`IAudioClient`, `IAudioCaptureClient`, …) — not a property store. Every lookup came
  back empty, and the fallback constant `"device"` filled every row, so the dropdown listed the same
  word over and over. Visible in Chris's log as `capture[system]:  ({0.0.0.00000000}.{…})` — the
  empty name before the id — plus repeated
  `capture: friendly-name lookup returned vt=0 (…activate/getvalue failed)`.

  Fixed anyway (`OpenPropertyStore(STGM_READ)`, the documented call), since the same lookup names
  the device in the log. The picker is gone because a saved device id could silently point at a
  device that no longer existed, and "use the default" is the one answer that is always true.

### Fixed
- **Tray checkmarks.** `MF_CHECKED` was applied to `IDM_PAUSE` unconditionally, so "Pause logging"
  always appeared ticked and "Start with Windows" never did. Now honours the per-item flag.

### What Chris reported
He ran it on Windows and asked for it to be released. He did not say which parts he checked, so this
release is marked "ran", not "confirmed" per-item. Specifically still unknown: whether background mode
actually cut CPU as measured, whether the tray checkmarks now behave, and whether device names appear
correctly in the log now that the lookup uses `OpenPropertyStore`. Fill this section in when he says.

### Tests
`cargo test --release` — 3 passed. New: `settings_roundtrip`, which pins the hand-rolled settings
JSON (no serde, so a misplaced placeholder silently drops a setting) and asserts that background mode
overrides `beam`/`live` without destroying them.

---

## v2.8 — one-click language install

**Status: Smoke-tested on Windows. Confirmed: model install, download, hot-swap, Bulgarian decoding.**

- `src/models.rs`: live listing of the tinyasr models folder from GitHub (not a hardcoded table —
  filenames aren't language codes like `bg-sr-hr-bs-sl-mk`), download + gunzip to a `.part` file then
  rename, `Slot = RwLock<Arc<Models>>` for runtime hot-swap, `tinypar.tpar` auto-detected.
- Endpoints `/api/models`, `/api/models/install`, `/api/models/use`; a `model` settings key.
- tinyasr **vendored** rather than taken from crates.io: Chris's published `tinyasr 0.1.0` predates
  `Models::load_file`, so the crates.io version doesn't build.

### Confirmed on Chris's machine (2027-01-01 log)
- `minipipe: installed bg-sr-hr-bs-sl-mk.tzf (languages: bg, sr, sr_latn, hr, bs, sl, mk)` — install
  and language detection work.
- It actually transcribed Bulgarian: `Защото имаме способността да крипцията…`
- Hot-swap back to the built-in and forward again both worked.
- Music skipping fired correctly (`35.7s skipped as music (flatness 0.089)`).
- Echo suppression fired: `45.5s dropped as echo of [mic] at +17s`.

### Still unconfirmed
- **French (`fr-de`) has never been verified to decode.** It loads, reports `langs: [fr, de]` and
  becomes active, but no real French test audio was ever available. Bulgarian working is evidence
  the mechanism works, not evidence French works.

---

## v2.7 — per-app tagging removed

**Status: Confirmed on Windows.**

Per-app audio tagging was ripped out entirely. Root cause of Chris's "nothing seems to be loading":
`list_sessions()` kept only sessions that were `Active` *and* had a readable stream volume, but `vol`
defaulted to **−100 dB** when the `IAudioStreamVolume` cast or `GetAllVolumes` failed, and the filter
was `vol <= -80 → skip`. When the list came back empty the loop did `acc.clear(); carry.clear();
continue;` — silently discarding all system audio, forever.

System audio is now the plain WASAPI loopback mix tagged `system`. Channel simplified from
`Sender<(String, Vec<f32>)>` to `Sender<Vec<f32>>`.

Confirmed: system audio logs continuously in every session since.

---

## Earlier

v1 → v2.6 are in `PROGRESSION.md` (kept out of the repo; it's a working bug history, not docs).

## Dependencies

53 crates, all checked against RustSec — zero findings.

- `ureq 3.6.1` with `rustls-no-provider` + `rustls-webpki-roots`, plus `rustls 0.23.49` with `ring`
  — avoids aws-lc-rs, which needs cmake/nasm for a static Windows build. Provider installed by hand
  in `main()`.
- `flate2 1.2.0` (`rust_backend`), `serde_json 1.0.145`, `windows 0.101.0`.
- `tinyasr` vendored by path.

Known wart: `rustls::crypto::ring::default_provider` is deprecated (no post-quantum support).

## Workflow

Work lands in the private `minipipe-dev` repo first. A release is promoted to the public
`minipipe` repo only after Chris has built and run it on Windows and the verification level above is
updated to match what he actually observed.