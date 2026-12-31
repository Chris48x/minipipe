#![cfg_attr(minipipe_gui, windows_subsystem = "windows")]

// minipipe — one-exe screen+sound memory: WASAPI mic + system-audio loopback,
// Silero VAD segmentation, embedded tinyasr INT4 Zipformer transcription,
// text-first JSONL log (audio optional), tiny built-in web UI.
// No logins, no deps, no installer.

mod capture;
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

const PREROLL: usize = 3200;      // 200 ms kept before speech onset
const MIN_SEG_S: f32 = 1.2;       // minimum segment buffer (s) — blips and half-words never get a decode

struct Segment { src: String, ts: i64, pcm: Vec<f32> }

struct Seg {
    vad: tinyasr::Vad,
    set: Arc<settings::SettingsStore>,
    paused: Arc<AtomicBool>,
    models: Option<Arc<tinyasr::Models>>,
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

impl Seg {
    fn new(vad_bytes: &[u8], src: &'static str, set: Arc<settings::SettingsStore>, paused: Arc<AtomicBool>,
           models: Option<Arc<tinyasr::Models>>, live: Arc<Live>) -> Self {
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
                        let _ = tx.send(Segment { src: self.src.clone(), ts: self.start_ts, pcm });
                    } else if std::env::var("MINIPIPE_DEBUG").is_ok() {
                        logln!("[{}] dropped {}s buffer / {:.2}s speech", self.src, pcm.len() as f32 / 16000.0, self.speech);
                    }
                } else if conf.live && !self.part_busy.load(Ordering::Relaxed) && self.buf.len() - self.last_part >= 32000 {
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
                            let slot = match src.as_str() { "mic" => &live.mic, "system" => &live.system, "file" => &live.file, _ => &live.app };
                            slot.lock().unwrap().gen
                        };
                        busy.store(true, Ordering::Relaxed);
                        std::thread::spawn(move || {
                            let text = decode_snapshot(&models, &lang, &snap);
                            let slot = match src.as_str() { "mic" => &live.mic, "system" => &live.system, "file" => &live.file, _ => &live.app };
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
        let slot = match self.src.as_str() { "mic" => &self.live.mic, "system" => &self.live.system, "file" => &self.live.file, _ => &self.live.app };
        let mut s = slot.lock().unwrap();
        s.gen += 1; // any in-flight partial decode for an older segment is now stale
        s.text.clear();
        s.ts = 0;
    }
}

/// Decode a snapshot with greedy beam-1 (partials don't need full quality).
fn decode_snapshot(models: &Arc<tinyasr::Models>, lang: &str, pcm: &[f32]) -> String {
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

fn main() {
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
        if has("--autostart") { s.autostart = true; }
        if has("--no-autostart") { s.autostart = false; }
        set.replace(s);
    }
    let conf = set.get();
    let port: u16 = conf.port;
    let days: i64 = conf.days;
    // use the machine, not a hardcoded 4; settings.threads (0 = auto) overrides
    let threads = if conf.threads > 0 { conf.threads as usize }
        else { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) };
    let paused = Arc::new(AtomicBool::new(false));
    let store = Arc::new(store::Store::new(data.join("data")).expect("data dir"));
    {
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

    logln!("minipipe {} — data {}", env!("CARGO_PKG_VERSION"), data.display());
    logln!("minipipe: {} threads, {} log entries loaded, storage {}",
        threads, store.count(), if conf.audio { "text + audio" } else { "text only" });
    let pruned = store.prune(days);
    if pruned > 0 { logln!("minipipe: pruned {pruned} old files"); }

    let mut m = tinyasr::Models::load(tinyasr::Files { asr: ASR_MODEL, vad: VAD_MODEL }).expect("load models");
    m.set_threads(threads);
    let models = Arc::new(m);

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

    // --- web UI: bind first, so the browser tab (and the tray) never race the listen ---
    let listener = match std::net::TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            logln!("web: bind {port}: {e} — another minipipe may already be running");
            return;
        }
    };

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

    web::serve(Arc::new(WebCtx { store, set, paused, models, live, started: Instant::now() }), UI, SETTINGS_UI, listener, count);
}

/// One capture source, watched every second: start/stop on the mic/system toggle,
/// restart when its device changes. The VAD pump reads until the capture thread's sender drops;
/// a non-empty source override on a block (system audio carries the active app's name) re-tags
/// the segment, so per-app logging needs no restart.
fn source_thread(
    name: &'static str,
    start: fn(Arc<AtomicBool>, String, Sender<(String, Vec<f32>)>) -> std::thread::JoinHandle<()>,
    vad_bytes: &'static [u8],
    models: Arc<tinyasr::Models>,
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
                let (ctx, crx): (Sender<(String, Vec<f32>)>, Receiver<(String, Vec<f32>)>) = channel();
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
                    for (ovr, block) in crx.iter() {
                        if !ovr.is_empty() { seg.src = ovr; }
                        seg.feed(&block, &stx2);
                    }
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

fn worker(models: Arc<tinyasr::Models>, store: Arc<store::Store>, set: Arc<settings::SettingsStore>, rx: Receiver<Segment>) {
    for seg in rx.iter() {
        let t0 = Instant::now();
        let conf = set.get();
        let dur = seg.pcm.len() as f32 / 16000.0;
        let text = match tinyasr::Transcription::new(&models, &conf.lang, conf.beam.max(1) as usize) {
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
        let dt = t0.elapsed().as_secs_f32();
        if dt > 0.001 { SPEED_X.store((dur / dt).to_bits(), Ordering::Relaxed); }
        if text.trim().is_empty() {
            logln!("[{}] {}s -> (no speech)", seg.src, dur);
            continue;
        }
        match store.push(&seg.src, seg.ts, &seg.pcm, text.clone(), conf.audio) {
            Ok(_) => logln!("[{}] {}s audio / {:.2}s decode ({}x): {}", seg.src, dur, dt, dur / dt.max(0.001), text.replace('\n', " ")),
            Err(e) => logln!("store: {e}"),
        }
    }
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