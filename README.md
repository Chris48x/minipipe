# minipipe v2.4

One .exe. No installer, no login, no dependencies, no cloud. It listens to your mic **and**
everything you hear, cuts it into speech segments with Silero VAD, transcribes them locally with
[ tinyasr ](https://github.com/dkaraush/tinyasr) (INT4 Zipformer, English model embedded), and
keeps a searchable log — screenpipe's audio core in 42 MB.

## Run it

1. Drop `minipipe.exe` anywhere (e.g. `C:\Tools\minipipe\`).
2. Double-click it. A browser tab opens at **http://127.0.0.1:8421**.
3. Talk. Speech shows up in the log within a second or two.

`minipipe.exe` = no console window (background use).
`minipipe-console.exe` = same thing with a console window showing live log lines — use it if
something looks wrong.

Windows will say "Windows protected your PC" the first time (the file isn't code-signed).
More info → Run anyway.

## What it writes

Everything lives in `minipipe-data\` next to the exe (falls back to `%APPDATA%\minipipe`):

```
minipipe-data\
  minipipe.log            activity log (HH:MM:SS, rotates at ~1 MB → minipipe.log.1)
  settings.json           settings, applied live
  data\log\YYYY-MM-DD.jsonl   one line per transcript — the single source of truth
  data\audio\YYYY-MM-DD\*.wav  only when "Store audio" is on (~2 MB per minute)
```

## Options

| flag | default | what |
|---|---|---|
| `--port N` | 8421 | web UI port (localhost only) |
| `--lang xx` | `en` | tinyasr language (`ru`, `uk` work — same embedded model) |
| `--days N` | 30 | delete audio older than N days (only matters with audio on) |
| `--threads N` | auto | CPU threads for decoding (0 = use all cores) |
| `--data DIR` | next to exe | where data goes |
| `--no-mic` / `--no-system` | off | disable one of the two sources |
| `--no-browser` | off | don't open a browser tab |
| `--autostart` / `--no-autostart` | | set/clear the HKCU Run entry |
| `--file X.wav` | | push a file through the same pipeline (testing) |

## Notes / limits

- Language is fixed to what the embedded `en-ru-uk` model covers; other languages need a different
  `.tzf` embedded (38 MB each).
- No screen capture, no OCR — audio only.
- System audio = whatever the default output device plays (WASAPI loopback), tagged per app:
  one app playing → that app's name; several at once → `system` (the mix); none → nothing logged.
- Mic and system audio are logged as separate entries, tagged `mic` / `system`.
- Everything stays on the machine. No network except the localhost UI.
- Built from `dkaraush/tinyasr` @ c2e03f26 (Apache-2.0, models included under the same terms).
