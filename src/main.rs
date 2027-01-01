#![cfg_attr(minipipe_gui, windows_subsystem = "windows")]

// minipipe — one-exe screen+sound memory: WASAPI mic + system-audio loopback,
// Silero VAD segmentation, embedded tinyasr INT4 Zipformer transcription,
// text-first JSONL log (audio optional), tiny built-in web UI.
// No logins, no deps, no installer.

mod capture;
mod models;
mod music;
mod settings;
mod store;
mod tray;
mod web;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{channel, Receiver, Sender};
use crate::web::{Live, WebCtx};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ASR_MODEL: &[u8] = include_bytes!("../models/en-ru-uk.tzf");
const VAD_MODEL: &[u8] = include_bytes!("../models/silero_vad.onnx");
const UI: &str = include_str!("../web/index.html");
const SETTINGS_UI: &str = include_str!("../web/settings.html");
const ALPINE: &str = include_str!("../web/alpine.min.js");
const APP_CSS: &str = include_str!("../web/app.css");
const APP_JS: &str = include_str!("../web/app.js");
const THEME_JS: &str = include_str!("../web/theme.js");
const SCENES_JS: &str = include_str!("../web/scenes.js");

const PREROLL: usize = 3200;      // 200 ms kept before speech onset
const MIN_SEG_S: f32 = 1.2;       // minimum segment buffer (s) — blips and half-words never get a decode
const MUSIC_FLAT_GATE: f32 = music::MUSIC_MIN; // flatness above this (system audio) = music, not speech

/// Backlog of finished-but-undecoded segments. Each one holds its own PCM (a 120 s segment is
/// ~7.7 MB), and the channel used to be unbounded — if decoding fell behind, memory grew without
/// limit. Counted in seconds of audio rather than segment count, which is what actually matters.
static QUEUED_SECS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
pub fn queued_secs() -> i64 { QUEUED_SECS.load(Ordering::Relaxed).max(0) }

/// Drop the newest segment past this much queued audio (~15 min). Capturing continues, so this
/// costs the dropped span rather than stalling the machine.
const MAX_QUEUED_SECS: i64 = 900;

/// Set by --verbose-log: put full transcripts back into minipipe.log. Off by default, so the
/// diagnostic log carries metadata only and the JSONL stays the single place text lives.
static VERBOSE_LOG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct Segment { src: String, ts: i64, pcm: Vec<f32> }

struct Seg {
    vad: tinyasr::Vad,
    set: Arc<settings::SettingsStore>,
    paused: Arc<AtomicBool>,
    models: Option<Arc<models::Slot>>,
    live: Arc<Live>,
    st: tinyasr::VadState,
    src: String, // "mic" / "system" / "file", or the name of the app whose audio is being logged
    buf: Vec<f32>,
    preroll: Vec<f32>,
    active: bool,
    silence: f32,
    speech: f32,    // seconds of above-threshold audio in the current segment
    recent_hot: std::collections::VecDeque<bool>, // last 3 VAD chunks: 2 of 3 above threshold = real speech, not a blip
    part_busy: Arc<AtomicBool>, // a partial decode is in flight: don't stack another on it
    start_ts: i64,
    last_part: usize, // samples in `buf` when the last partial was launched
    carry: Vec<f32>,   // < 512 samples left over from the previous block
}

/// Which live slot a source's partial goes in. Sources are only ever "mic", "system" or "file".
fn live_slot<'a>(live: &'a Live, src: &str) -> &'a Mutex<crate::web::LiveSlot> {
    match src { "mic" => &live.mic, "file" => &live.file, _ => &live.system }
}

impl Seg {
    fn new(vad_bytes: &[u8], src: &'static str, set: Arc<settings::SettingsStore>, paused: Arc<AtomicBool>,
           models: Option<Arc<models::Slot>>, live: Arc<Live>) -> Self {
        Seg {
            vad: tinyasr::Vad::from_onnx(vad_bytes).expect("vad model"),
            set, paused, models, live,
            st: tinyasr::VadState::new(),
            src: src.into(), buf: Vec::new(), preroll: Vec::new(), active: false, silence: 0.0, speech: 0.0,
            recent_hot: std::collections::VecDeque::new(), part_busy: Arc::new(AtomicBool::new(false)),
            start_ts: 0, last_part: 0, carry: Vec::new(),
        }
    }
    /// Feed 16 kHz mono; emits finished segments.
    fn feed(&mut self, x: &[f32], tx: &Sender<Segment>) {
        if self.paused.load(Ordering::Relaxed) { self.preroll.clear(); self.buf.clear(); self.recent_hot.clear(); return; }
        let conf = self.set.get();
        let mut stream: Vec<f32> = Vec::with_capacity(self.carry.len() + x.len());
        std::mem::swap(&mut self.carry, &mut stream);
        stream.extend_from_slice(x);
        for c in stream.chunks_exact(512) {
            let p = self.vad.chunk(&mut self.st, c);
            let hot = p > 0.5;
            // a blip is one hot chunk among cold ones; real speech is 2 of the last 3
            self.recent_hot.push_back(hot);
            if self.recent_hot.len() > 3 { self.recent_hot.pop_front(); }
            if !self.active {
                self.preroll.extend_from_slice(c);
                if self.preroll.len() > PREROLL { let d = self.preroll.len() - PREROLL; self.preroll.drain(..d); }
                if hot && self.recent_hot.iter().filter(|&&h| h).count() >= 2 {
                    self.active = true;
                    self.start_ts = store::now() - ((self.preroll.len() as f32 / 16000.0) as i64);
                    self.buf = std::mem::take(&mut self.preroll);
                    self.silence = 0.0;
                    self.speech = c.len() as f32 / 16000.0;
                    self.last_part = 0;
                }
            } else {
                self.buf.extend_from_slice(c);
                if hot { self.silence = 0.0; self.speech += c.len() as f32 / 16000.0; }
                else { self.silence += c.len() as f32 / 16000.0; }
                let trail = conf.trail_ms as f32 / 1000.0;
                let maxseg = (conf.max_s.max(5) as usize) * 16000;
                if self.silence >= trail || self.buf.len() >= maxseg {
                    self.active = false;
                    self.preroll.clear();
                    let pcm = std::mem::take(&mut self.buf);
                    // VAD junk filter: blips and half-words are sub-1.2 s buffers (the Windows log's
                    // 9 sub-2 s entries were noise); hot-chunk time is useless on quiet mics, where
                    // real speech barely crosses p > 0.5, so the buffer length is the metric.
                    if (pcm.len() as f32 / 16000.0) >= MIN_SEG_S {
                        self.clear_live();
                        let secs = (pcm.len() as f32 / 16000.0) as i64;
                        if QUEUED_SECS.fetch_add(secs, Ordering::Relaxed) + secs > MAX_QUEUED_SECS {
                            QUEUED_SECS.fetch_sub(secs, Ordering::Relaxed);
                            logln!("[{}] backlog over {}s — dropped {:.1}s segment", self.src, MAX_QUEUED_SECS, secs as f32);
                        } else {
                            let _ = tx.send(Segment { src: self.src.clone(), ts: self.start_ts, pcm });
                        }
                    } else if std::env::var("MINIPIPE_DEBUG").is_ok() {
                        logln!("[{}] dropped {}s buffer / {:.2}s speech", self.src, pcm.len() as f32 / 16000.0, self.speech);
                    }
                } else if conf.eff_live() && !self.part_busy.load(Ordering::Relaxed)
                    && !WORKER_BUSY.load(Ordering::Relaxed)
                    && self.buf.len() - self.last_part >= 32000 {
                    // live partial: re-decode what's recorded so far every ~2 s. Only the newest
                    // ~12 s — re-decoding the whole buffer every 2 s turned a 60 s segment into 30
                    // full decodes (CPU spikes, and the worker starved on slow machines). One at a
                    // time: a partial still running means the machine can't keep up, so wait.
                    if let Some(models) = self.models.clone() {
                        let start = self.buf.len().saturating_sub(12 * 16000);
                        let snap = self.buf[start..].to_vec();
                        let live = self.live.clone();
                        let src = self.src.clone();
                        let lang = conf.lang.clone();
                        let busy = self.part_busy.clone();
                        let gen = {
                            let slot = live_slot(&live, &src);
                            slot.lock().unwrap().gen
                        };
                        busy.store(true, Ordering::Relaxed);
                        std::thread::spawn(move || {
                            let text = decode_snapshot(&models.get(), &lang, &snap);
                            let slot = live_slot(&live, &src);
                            let mut s = slot.lock().unwrap();
                            if s.gen == gen { s.text = text; s.src = src.clone(); s.ts = store::now(); }
                            busy.store(false, Ordering::Relaxed);
                        });
                        self.last_part = self.buf.len();
                    }
                }
            }
        }
        let n = stream.len() % 512;
        self.carry = if n == 0 { Vec::new() } else { stream[stream.len() - n..].to_vec() };
    }

    fn clear_live(&self) {
        let slot = live_slot(&self.live, &self.src);
        let mut s = slot.lock().unwrap();
        s.gen += 1; // any in-flight partial decode for an older segment is now stale
        s.text.clear();
        s.ts = 0;
    }
}

/// Decode a snapshot with greedy beam-1 (partials don't need full quality).
fn decode_snapshot(models: &tinyasr::Models, lang: &str, pcm: &[f32]) -> String {
    let Ok(mut tr) = tinyasr::Transcription::new(models, lang, 1) else { return String::new() };
    tr.push(pcm);
    tr.finish();
    let mut out = String::new();
    for words in tr {
        for w in &words {
            if !out.is_empty() && !w.join { out.push(' '); }
            out.push_str(&w.text);
        }
    }
    out
}

/// Log line: appended to <data>/minipipe.log (always) and echoed to stderr (console builds).
/// The file carries local HH:MM:SS timestamps and rotates at ~1 MB (previous kept as .1).
#[macro_export]
macro_rules! logln {
    ($($a:tt)*) => {{
        let m = format!($($a)*);
        $crate::log_write(&m);
        eprintln!("{m}");
    }};
}

static LOGF: Mutex<Option<std::fs::File>> = Mutex::new(None);
static LOGPATH: Mutex<Option<PathBuf>> = Mutex::new(None);
static LOGLEN: AtomicUsize = AtomicUsize::new(0);
const LOG_ROTATE: usize = 1024 * 1024;

fn log_write(msg: &str) {
    if let Ok(mut g) = LOGF.lock() {
        if let Some(f) = g.as_mut() {
            use std::io::Write;
            let line = format!("{} {msg}\n", hms(store::now()));
            let _ = f.write_all(line.as_bytes());
            let len = LOGLEN.fetch_add(line.len(), Ordering::Relaxed) + line.len();
            if len >= LOG_ROTATE {
                // rotate: minipipe.log -> minipipe.log.1 (replacing the old .1), fresh file
                let path = LOGPATH.lock().ok().and_then(|p| p.clone());
                if let Some(path) = path {
                    let _ = std::fs::remove_file(path.with_extension("log.1"));
                    let _ = std::fs::rename(&path, path.with_extension("log.1"));
                    *g = std::fs::File::create(&path).ok();
                    LOGLEN.store(0, Ordering::Relaxed);
                }
            }
        }
    }
}

/// Local wall-clock HH:MM:SS for a unix timestamp.
fn hms(ts: i64) -> String {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows::Win32::System::Time::{FileTimeToSystemTime, TzSpecificLocalTimeToSystemTime};
        // unix seconds → UTC FILETIME (100 ns since 1601) → local wall clock via the machine's TZ
        let ft100 = ((ts.max(0) as u64).saturating_add(11_644_473_600)) * 10_000_000;
        let ftu = FILETIME { dwLowDateTime: ft100 as u32, dwHighDateTime: (ft100 >> 32) as u32 };
        let mut stu = SYSTEMTIME::default();
        unsafe { FileTimeToSystemTime(&ftu, &mut stu) };
        let mut stl = SYSTEMTIME::default();
        if unsafe { TzSpecificLocalTimeToSystemTime(None, &stu, &mut stl) }.is_ok() {
            return format!("{:02}:{:02}:{:02}", stl.wHour, stl.wMinute, stl.wSecond);
        }
        format!("{:02}:{:02}:{:02}", stu.wHour, stu.wMinute, stu.wSecond)
    }
    #[cfg(not(windows))]
    {
        #[repr(C)]
        struct Tm { sec: i32, min: i32, hour: i32, mday: i32, mon: i32, year: i32, wday: i32, yday: i32, isdst: i32, gmtoff: i64, zone: *const u8 }
        extern "C" { fn localtime_r(t: *const i64, tm: *mut Tm) -> *mut Tm; }
        let mut tm = Tm { sec: 0, min: 0, hour: 0, mday: 0, mon: 0, year: 0, wday: 0, yday: 0, isdst: 0, gmtoff: 0, zone: std::ptr::null() };
        unsafe { localtime_r(&ts, &mut tm) };
        format!("{:02}:{:02}:{:02}", tm.hour, tm.min, tm.sec)
    }
}

/// Rolling decode speed (audio seconds per wall-clock second), f32 bits.
static SPEED_X: AtomicU32 = AtomicU32::new(0);
pub fn speed_x() -> f32 { f32::from_bits(SPEED_X.load(Ordering::Relaxed)) }

/// True while the transcription worker is decoding a full segment. Live partials check this:
/// they used to run concurrently with the worker, and both grabbed every core
/// (`Models::set_threads` is global), which is where the 60 s segments that took 21 s / 31 s
/// came from — 2.8× and 1.9× realtime on a machine that otherwise does 40–100×.
static WORKER_BUSY: AtomicBool = AtomicBool::new(false);

/// Cores on this machine, cached so the settings handler can recompute the decode thread count
/// when background mode is toggled (the pool is built when the model loads).
static CORES: AtomicU32 = AtomicU32::new(0);
pub fn cores() -> usize { let c = CORES.load(Ordering::Relaxed); if c == 0 { 4 } else { c as usize } }

fn main() {
    // ureq is built with `rustls-no-provider` so the tree stays on ring instead of aws-lc-rs (which
    // would want cmake/nasm for a static Windows build). That means picking the provider by hand.
    let _ = rustls::crypto::ring::default_provider().install_default();

    let args: Vec<String> = std::env::args().collect();
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).cloned());
    let has = |k: &str| args.iter().any(|a| a == k);

    // --- tuning hook: score a wav's spectral flatness and exit (music vs speech) ---
    if let Some(f) = get("--score") {
        let gate = get("--gate").and_then(|g| g.parse().ok()).unwrap_or(0.01);
        let bytes = std::fs::read(&f).expect("read file");
        let (mono, rate) = parse_wav(&bytes);
        let pcm = capture::resample(&mono, rate, 16000);
        println!("{:.4} ({}s, gate {gate})", music::mean_flatness(&pcm, gate), pcm.len() as f32 / 16000.0);
        return;
    }

    let data = data_dir(get("--data"));
    // Open the log file first: in the GUI build there is no console, so anything logged before
    // this point (including a bind failure) would otherwise vanish.
    {
        let _ = std::fs::create_dir_all(&data); // the log lives directly in it
        let logpath = data.join("minipipe.log");
        // rotate a log that grew past the limit while we were away
        if let Ok(m) = std::fs::metadata(&logpath) {
            if m.len() >= LOG_ROTATE as u64 {
                let _ = std::fs::remove_file(logpath.with_extension("log.1"));
                let _ = std::fs::rename(&logpath, logpath.with_extension("log.1"));
            }
        }
        *LOGF.lock().unwrap() = std::fs::OpenOptions::new().create(true).append(true).open(&logpath).ok();
        if let Ok(m) = std::fs::metadata(&logpath) { LOGLEN.store(m.len() as usize, Ordering::Relaxed); }
        *LOGPATH.lock().unwrap() = Some(logpath);
    }
    let set = Arc::new(settings::SettingsStore::new(&data));
    // CLI flags win over the saved file, and get written back so the next run keeps them
    {
        let mut s = set.get();
        if let Some(v) = get("--port").and_then(|v| v.parse().ok()) { s.port = v; }
        if let Some(v) = get("--lang") { s.lang = v; }
        if let Some(v) = get("--days").and_then(|v| v.parse().ok()) { s.days = v; }
        if let Some(v) = get("--threads").and_then(|v| v.parse().ok()) { s.threads = v; }
        if has("--no-mic") { s.mic = false; }
        if has("--no-system") { s.system = false; }
        if has("--no-browser") { s.browser = false; }
        if has("--verbose-log") { VERBOSE_LOG.store(true, std::sync::atomic::Ordering::Relaxed); }
        if has("--autostart") { s.autostart = true; }
        if has("--no-autostart") { s.autostart = false; }
        set.replace(s);
    }
    let conf = set.get();
    let port: u16 = conf.port;
    let days: i64 = conf.days;

    // Bind before anything expensive. A second instance used to load the 38 MB models, start WASAPI
    // and spin up the VAD threads, then die on the bind — leaving two minipipes fighting over the
    // same log files. Now it just points the browser at the running one and exits.
    let listener = match std::net::TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            logln!("web: bind {port}: {e} — another minipipe is already running");
            if conf.browser {
                let url = format!("http://127.0.0.1:{port}");
                open_browser(&url);
            }
            return;
        }
    };
    // use the machine, not a hardcoded 4; settings.threads (0 = auto) overrides. Background mode
    // caps it instead (see Settings::eff_threads) so a finished segment doesn't wake every core.
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    CORES.store(cores as u32, Ordering::Relaxed);
    let threads = conf.eff_threads(cores);
    let paused = Arc::new(AtomicBool::new(false));
    let store = Arc::new(store::Store::new(data.join("data")).expect("data dir"));

    logln!("minipipe {} — data {}", env!("CARGO_PKG_VERSION"), data.display());
    logln!("minipipe: {} threads, {} log entries loaded, storage {}",
        threads, store.count(), if conf.audio { "text + audio" } else { "text only" });
    let pruned = store.prune(days);
    if pruned > 0 { logln!("minipipe: pruned {pruned} old files"); }

    // The recognizer in use: whatever was downloaded into <data>/models, or the English model
    // baked into the exe. Swappable at runtime from Settings, so no restart is needed.
    let mdir = models::dir(&data);
    let mut m = models::load(&mdir, &conf.model, VAD_MODEL, ASR_MODEL, threads)
        .unwrap_or_else(|e| { logln!("minipipe: {e} — falling back to the built-in model");
                             models::load(&mdir, "", VAD_MODEL, ASR_MODEL, threads).expect("load models") });
    let _ = &mut m;
    let models = Arc::new(models::Slot::new(m));
    logln!("minipipe: recognizer {} — languages {}", if conf.model.is_empty() { "built-in (en-ru-uk)".to_string() } else { conf.model.clone() },
        models.langs().join(", "));

    // --- transcription worker ---
    let (stx, srx): (Sender<Segment>, Receiver<Segment>) = channel();
    {
        let models = models.clone();
        let store = store.clone();
        let setw = set.clone();
        std::thread::spawn(move || worker(models, store, setw, srx));
    }

    // --- capture sources: watched so toggles and device changes apply without a restart ---
    autostart_set(conf.autostart);
    let live = Arc::new(Live::default());
    source_thread("mic", capture::start_mic, VAD_MODEL, models.clone(), stx.clone(), set.clone(), paused.clone(), live.clone());
    source_thread("system", capture::start_system, VAD_MODEL, models.clone(), stx.clone(), set.clone(), paused.clone(), live.clone());

    // --- offline ingest: push a wav through the same VAD pipeline, then keep serving ---
    if let Some(f) = get("--file") {
        let bytes = std::fs::read(&f).expect("read file");
        let (mono, rate) = parse_wav(&bytes);
        let pcm = capture::resample(&mono, rate, 16000);
        let tx = stx.clone();
        let setf = set.clone();
        let pausedf = paused.clone();
        let modelsf = models.clone();
        let livef = live.clone();
        std::thread::spawn(move || {
            let mut seg = Seg::new(VAD_MODEL, "file", setf, pausedf, Some(modelsf), livef);
            for block in pcm.chunks(4800) { seg.feed(block, &tx); }
            let last = std::mem::take(&mut seg.buf);
            if !last.is_empty() { let _ = tx.send(Segment { src: "file".into(), ts: seg.start_ts, pcm: last }); }
            seg.clear_live();
        });
    }

    let count = Arc::new(AtomicUsize::new(0));
    let c2 = count.clone();
    let s2 = store.clone();
    std::thread::spawn(move || {
        loop {
            c2.store(s2.count(), Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
    });

    // --- web UI: the listener was bound at startup, before the models and the capture threads ---
    if conf.browser {
        let url = format!("http://127.0.0.1:{port}");
        std::thread::spawn(move || { open_browser(&url); });
    }

    // tray icon (Windows): own thread, blocks in its message loop
    {
        let ctrl = tray::Ctrl {
            paused: paused.clone(),
            port,
            settings: set.clone(),
            data_dir: data.clone(),
        };
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tray::run(ctrl)));
            if r.is_err() { logln!("tray: crashed — running without the tray icon"); }
        });
    }

    web::serve(Arc::new(WebCtx { store, set, paused, models, live, data: data.clone(), started: Instant::now() }), UI, SETTINGS_UI, ALPINE, APP_CSS, APP_JS, THEME_JS, SCENES_JS, listener, count);
}

/// One capture source, watched every second: start/stop on the mic/system toggle,
/// restart when its device changes. The VAD pump reads until the capture thread's sender drops;
fn source_thread(
    name: &'static str,
    start: fn(Arc<AtomicBool>, String, Sender<Vec<f32>>) -> std::thread::JoinHandle<()>,
    vad_bytes: &'static [u8],
    models: Arc<models::Slot>,
    stx: Sender<Segment>,
    set: Arc<settings::SettingsStore>,
    paused: Arc<AtomicBool>,
    live: Arc<Live>,
) {
    std::thread::spawn(move || {
        let mut up = false;
        let mut dev = String::new();
        let mut quit = Arc::new(AtomicBool::new(false));
        loop {
            let conf = set.get();
            let want = if name == "mic" { conf.mic } else { conf.system };
            let wdev = if name == "mic" { conf.mic_dev.clone() } else { conf.sys_dev.clone() };
            if want && (!up || wdev != dev) {
                quit.store(true, Ordering::Relaxed); // stop the previous instance, if any
                let (ctx, crx): (Sender<Vec<f32>>, Receiver<Vec<f32>>) = channel();
                let q = Arc::new(AtomicBool::new(false));
                start(q.clone(), wdev.clone(), ctx);
                up = true;
                dev = wdev;
                quit = q;
                let models2 = models.clone();
                let stx2 = stx.clone();
                let paused2 = paused.clone();
                let live2 = live.clone();
                let set2 = set.clone();
                std::thread::spawn(move || {
                    let mut seg = Seg::new(vad_bytes, name, set2, paused2, Some(models2), live2);
                    for block in crx.iter() { seg.feed(&block, &stx2); }
                });
            } else if !want && up {
                quit.store(true, Ordering::Relaxed);
                up = false;
                dev.clear();
                logln!("capture[{name}]: off");
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

fn worker(models: Arc<models::Slot>, store: Arc<store::Store>, set: Arc<settings::SettingsStore>, rx: Receiver<Segment>) {
    // Recent transcripts, for collapsing the mic/system double-capture: the speakers feed the mic,
    // so the same sentence used to be logged twice (once [mic], once [system]) seconds apart.
    let mut recent: Vec<(i64, String, String)> = Vec::new(); // (ts, src, normalised text)
    for seg in rx.iter() {
        let t0 = Instant::now();
        let conf = set.get();
        let dur = seg.pcm.len() as f32 / 16000.0;
        QUEUED_SECS.fetch_sub(dur as i64, Ordering::Relaxed);
        // Opt-in music filter, system audio only: speech (even quiet mic speech) scores spectral
        // flatness ~0.001–0.02, music 0.05–0.2. The 0.05 gate fires on clearly tonal audio and
        // leaves voice untouched — that's why it's opt-in and off the mic path entirely.
        if conf.music_skip && seg.src != "mic" && dur >= 8.0 {
            let flat = music::mean_flatness(&seg.pcm, 0.01);
            if flat >= MUSIC_FLAT_GATE {
                logln!("[{}] {:.1}s skipped as music (flatness {:.3})", seg.src, dur, flat);
                continue;
            }
        }
        let text = {
            WORKER_BUSY.store(true, Ordering::Relaxed);
            let r = match tinyasr::Transcription::new(&models.get(), &conf.lang, conf.eff_beam() as usize) {
                Ok(mut tr) => {
                    tr.push(&seg.pcm);
                    tr.finish();
                    let mut out = String::new();
                    for words in tr {
                        for w in &words {
                            if !out.is_empty() && !w.join { out.push(' '); }
                            out.push_str(&w.text);
                        }
                    }
                    out
                }
                Err(e) => { logln!("transcribe: {e}"); String::new() }
            };
            WORKER_BUSY.store(false, Ordering::Relaxed);
            r
        };
        let dt = t0.elapsed().as_secs_f32();
        if dt > 0.001 { SPEED_X.store((dur / dt).to_bits(), Ordering::Relaxed); }
        if text.trim().is_empty() {
            logln!("[{}] {:.1}s -> (no speech)", seg.src, dur);
            continue;
        }
        // Same words from the other source within 20 s = the same audio heard twice (speakers →
        // mic, or two apps). Keep the first, drop the echo.
        let norm = normalise(&text);
        if let Some((ts, src, _)) = recent.iter().rev().find(|(ts, src, prev)| {
            *src != seg.src && seg.ts - *ts <= 20 && similar(prev, &norm)
        }) {
            logln!("[{}] {:.1}s dropped as echo of [{}] at +{}s", seg.src, dur, src, seg.ts - ts);
            continue;
        }
        recent.push((seg.ts, seg.src.clone(), norm));
        if recent.len() > 24 { recent.drain(..recent.len() - 24); }
        match store.push(&seg.src, seg.ts, &seg.pcm, text.clone(), conf.audio) {
            Ok(_) => {
                // The JSONL is the source of truth for what was said. minipipe.log is a
                // diagnostic file, so by default it carries metadata only — previously it
                // duplicated the full transcript, which meant the day's conversations (and
                // anything private in them) sat in plaintext beside the JSONL for no reason.
                // --verbose-log puts the text back.
                if VERBOSE_LOG.load(std::sync::atomic::Ordering::Relaxed) {
                    logln!("[{}] {:.1}s audio / {:.2}s decode ({:.1}x): {}", seg.src, dur, dt, dur / dt.max(0.001), text.replace('\n', " "));
                } else {
                    let words = text.split_whitespace().count();
                    logln!("[{}] {:.1}s audio / {:.2}s decode ({:.1}x), {} words", seg.src, dur, dt, dur / dt.max(0.001), words);
                }
            }
            Err(e) => logln!("store: {e}"),
        }
    }
}

/// Lowercase, strip punctuation, collapse whitespace — a stable key for "is this the same sentence".
fn normalise(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// True when two normalised strings share most of their words. Word overlap, not edit distance:
/// two decodes of the same audio differ by inserted/dropped words, not by typos.
fn similar(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() { return false; }
    if a == b { return true; }
    let wa: Vec<&str> = a.split(' ').collect();
    let wb: Vec<&str> = b.split(' ').collect();
    if wa.len() < 4 || wb.len() < 4 { return false; } // too short to judge
    let set: std::collections::HashSet<&str> = wa.iter().copied().collect();
    let shared = wb.iter().filter(|w| set.contains(*w)).count();
    let shortest = wa.len().min(wb.len());
    shared as f32 / shortest as f32 >= 0.75
}

fn data_dir(arg: Option<String>) -> PathBuf {
    if let Some(d) = arg { return PathBuf::from(d); }
    let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("minipipe-data")));
    if let Some(d) = exe {
        if std::fs::create_dir_all(&d).is_ok() { return d; }
    }
    let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(appdata).join("minipipe")
}

/// HKCU Run entry so minipipe starts with Windows (no admin needed).
#[cfg(windows)]
pub fn autostart_set(on: bool) {
    use windows::Win32::System::Registry::*;
    use windows::core::PCWSTR;
    const SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    let wide: Vec<u16> = SUBKEY.encode_utf16().chain(std::iter::once(0)).collect();
    let name: Vec<u16> = "minipipe".encode_utf16().chain(std::iter::once(0)).collect();
    let mut key = HKEY::default();
    let hr = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(wide.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPEN_CREATE_OPTIONS(0),
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if hr.is_err() { logln!("autostart: open Run key failed {hr}"); return; }
    if !on {
        let hr = unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) };
        let _ = unsafe { RegCloseKey(key) };
        if hr.is_ok() { logln!("autostart: removed"); }
        return;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let cmd = format!("\"{}\"", exe.display());
    let bytes: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
    let hr = unsafe {
        RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(std::slice::from_raw_parts(
            bytes.as_ptr() as *const u8, bytes.len() * 2)))
    };
    let _ = unsafe { RegCloseKey(key) };
    logln!("autostart: {} -> {}", if hr.is_ok() { "set" } else { "FAILED" }, cmd);
}

#[cfg(not(windows))]
pub fn autostart_set(_on: bool) {}

#[cfg(windows)]
fn open_browser(url: &str) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .creation_flags(0x08000000)
        .spawn();
}

#[cfg(not(windows))]
fn open_browser(url: &str) {
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

/// Minimal WAV reader → (mono f32, rate).
fn parse_wav(b: &[u8]) -> (Vec<f32>, u32) {
    let mut i = 12usize;
    let mut rate = 16000u32;
    let mut channels = 1u32;
    let mut bits = 16u32;
    let mut data: &[u8] = &[];
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let size = u32::from_le_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
        match id {
            b"fmt " if i + 8 + 16 <= b.len() => {
                channels = u16::from_le_bytes([b[i + 10], b[i + 11]]) as u32;
                rate = u32::from_le_bytes([b[i + 12], b[i + 13], b[i + 14], b[i + 15]]);
                bits = u16::from_le_bytes([b[i + 22], b[i + 23]]) as u32;
            }
            b"data" => data = &b[i + 8..(i + 8 + size).min(b.len())],
            _ => {}
        }
        i += 8 + size + (size & 1);
    }
    let samples: Vec<f32> = match bits {
        32 => data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
        24 => data.chunks_exact(3).map(|c| (i32::from_le_bytes([c[0], c[1], c[2], 0]) >> 8) as f32 / 8388608.0).collect(),
        _ => data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect(),
    };
    let mono: Vec<f32> = if channels <= 1 { samples } else {
        samples.chunks(channels as usize).map(|f| f.iter().sum::<f32>() / channels as f32).collect()
    };
    (mono, rate.max(1))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_audio_is_not_classified_as_music() {
        // Chris's v3 log dropped a 24.2s segment with "flatness 1.000". mean_flatness used
        // to return 1.0 when no frame cleared the energy gate, and 1.0 sits above the music
        // gate, so effectively-silent audio was silently thrown away as music.
        let silence = vec![0.0f32; 16000 * 24];
        assert!(music::mean_flatness(&silence, 0.01) < MUSIC_FLAT_GATE,
            "silence must stay below the music gate");
        // and too-short input takes the same path
        assert!(music::mean_flatness(&[0.0f32; 32], 0.01) < MUSIC_FLAT_GATE);
    }

    #[test]
    fn music_gate_direction() {
        // Speech is harmonic (low flatness), music is broadband (higher). A pure tone must
        // read as music and white noise must read even higher.
        let tone: Vec<f32> = (0..16000).map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 16000.0).sin() * 0.5).collect();
        let noise: Vec<f32> = (0..16000).map(|i| ((i * 1103515245 + 12345) % 1000) as f32 / 1000.0 - 0.5).collect();
        let f_tone = music::mean_flatness(&tone, 0.01);
        let f_noise = music::mean_flatness(&noise, 0.01);
        assert!(f_tone < MUSIC_FLAT_GATE, "a pure 440Hz tone is about as tonal as it gets, {}", f_tone);
        assert!(f_noise > f_tone, "white noise should be flatter than a tone: {} vs {}", f_noise, f_tone);
    }

    #[test]
    fn echo_detection() {
        // the Windows log's actual mic/system pairs
        assert!(similar(
            &normalise("All I know is the story they gave me of them being the franchise owners okay that's fine I'm just asking a couple questions too so I'm going to say"),
            &normalise("All I know is the story they gave me of them being the franchise owners okay that's fine I'm just asking a couple questions too so I'm going to say")));
        assert!(similar(
            &normalise("They shut off my internet they took down my cameras and they're changing my locks"),
            &normalise("Five year agreement we determined they shot off my internet they took down my cameras and they're changing my luck")));
        // genuinely different speech must NOT collapse
        assert!(!similar(
            &normalise("The Windows telemetry has gotten really bad we've been talking about it for a long time now"),
            &normalise("In Beijing a Chinese programmer is hunched over his Windows laptop and he is furious")));
        assert!(!similar(&normalise("hello there"), &normalise("good morning")));
    }
    /// Settings json is written by hand (no serde), so a misplaced placeholder or a key missing
    /// from merge() silently drops a setting. This pins the round trip and the bg-mode overrides.
    #[test]
    fn settings_roundtrip() {
        let s = settings::Settings { bg: true, ..Default::default() };
        let back = settings::Settings::load_from_str(&s.json());
        assert!(back.bg, "bg did not survive the round trip");
        // background mode forces greedy decoding and no partials, but does not overwrite the
        // user's own choices — turning it back off must restore them.
        assert_eq!(back.eff_beam(), 1);
        assert!(!back.eff_live());
        let off = settings::Settings { bg: false, beam: 8, live: true, ..Default::default() };
        assert_eq!(off.eff_beam(), 8);
        assert!(off.eff_live());
        let s2 = settings::Settings { bg: true, beam: 8, live: true, ..Default::default() };
        assert_eq!(s2.eff_beam(), 1, "bg must win over beam 8");
        assert!(!s2.eff_live(), "bg must win over live");
        // background mode must not use every core: that is what caused the 20–40% CPU spikes.
        let cores = 16;
        assert_eq!(settings::Settings { bg: true, ..Default::default() }.eff_threads(cores), 2);
        assert_eq!(settings::Settings { bg: false, threads: 0, ..Default::default() }.eff_threads(cores), cores,
            "threads 0 still means all cores when bg is off");
        assert_eq!(settings::Settings { bg: false, threads: 8, ..Default::default() }.eff_threads(cores), 8);
        assert_eq!(settings::Settings { bg: true, bg_threads: 64, ..Default::default() }.eff_threads(4), 4,
            "never ask for more threads than the machine has");
    }

    #[test]
    fn jsonl_roundtrip() {
        let e = store::Entry { t: 1798730174, src: "mic".into(), dur: 2.6, text: "quote \"here\"\nnewline".into(), file: String::new() };
        let line = format!("{{\"t\":{},\"src\":\"{}\",\"dur\":{:.2},\"text\":{}}}", e.t, e.src, e.dur, store::json_str(&e.text));
        let back = store::parse_entry(&line).unwrap();
        assert_eq!(back.text, e.text);
        assert_eq!(back.src, "mic");
    }

    #[test]
    fn malformed_jsonl_is_tolerated() {
        // The log is a plain file on disk; a truncated write or a hand-edit shouldn't crash
        // startup or silently drop the good lines around it.
        assert!(store::parse_entry("").is_none());
        assert!(store::parse_entry("not json at all").is_none());
        assert!(store::parse_entry("{").is_none());
        assert!(store::parse_entry("{\"t\":123}").is_none(), "no src means not an entry");
        assert!(store::parse_entry("{\"src\":42,\"t\":1}").is_none(), "non-string src");
        assert!(store::parse_entry("[]").is_none());
        // well-formed but partial: these should parse with defaults
        let e = store::parse_entry("{\"src\":\"mic\"}").unwrap();
        assert_eq!(e.src, "mic");
        assert_eq!(e.t, 0);
        assert_eq!(e.text, "");
        // escapes the old hand-rolled parser got wrong
        let e = store::parse_entry(r#"{"src":"mic","t":1,"text":"a\"b\nc\u0041"}"#).unwrap();
        assert_eq!(e.text, "a\"b\ncA");
        // a trailing newline, as every real line has
        assert!(store::parse_entry("{\"src\":\"system\",\"t\":5}").is_some());
    }

    #[test]
    fn audio_deletion_survives_a_restart() {
        // delete_all_audio used to clear `file` in memory only. The JSONL kept its reference, so
        // the next launch read it straight back and offered audio that had been deleted.
        let tmp = std::env::temp_dir().join(format!("mp-del-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let store = store::Store::new(tmp.clone()).expect("open store");
        store.push("mic", 1798730174, &[0.0f32; 16000], "one".into(), true).expect("push");
        assert!(std::fs::read_dir(tmp.join("audio")).is_ok());
        assert_eq!(store.delete_all_audio(), 1);

        // reopen from disk: this is the restart
        let reopened = store::Store::new(tmp.clone()).expect("reopen");
        let entries = reopened.count();
        assert_eq!(entries, 1, "the entry itself must survive");
        // and it must not still point at a wav
        let body = std::fs::read_to_string(
            std::fs::read_dir(tmp.join("log")).map(|mut rd| rd.next().unwrap().unwrap().path()).unwrap())
            .unwrap();
        assert!(!body.contains("\"file\""), "jsonl must not keep a dead reference: {body}");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
