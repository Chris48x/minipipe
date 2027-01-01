// Settings: a small JSON file next to the log, applied live where possible.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

#[derive(Clone, Debug)]
pub struct Settings {
    pub mic: bool,
    pub system: bool,
    pub lang: String,
    pub trail_ms: u32,   // stop a segment after this much silence
    pub max_s: u32,      // hard cap on one segment
    pub days: i64,       // keep audio this long
    pub port: u16,       // web UI port (applies on restart)
    pub browser: bool,   // open a browser tab on start
    pub autostart: bool, // HKCU Run entry
    // --- v2 ---
    pub audio: bool,     // store wav segments too (default off: text-only)
    pub beam: u32,       // decoder beam width (1 = greedy/fastest)
    pub live: bool,      // live partial transcripts while a segment is still recording
    pub threads: u32,    // decode threads; 0 = use the machine's core count
    pub music_skip: bool, // skip long tonal (music) segments in system audio before decoding
    pub mic_dev: String, // device id ("", = default endpoint)
    pub sys_dev: String, // device id ("", = default endpoint)
    pub model: String,   // recognizer file in <data>/models ("", = the built-in en-ru-uk)
    /// Background mode: log quietly and cheaply instead of transcribing in real time.
    /// Forces live partials off and beam to 1, without overwriting the user's own beam/live
    /// settings — toggling it off must put back exactly what was there before.
    /// Measured on Chris's machine (192 min of audio): live partials were 69% of all decode CPU
    /// and beam 8 was 3.7x slower per second than beam 1, so this cuts decode work ~12x.
    pub bg: bool,
    /// Threads background mode may use. 2 keeps the burst small; decode is fast enough that it
    /// barely matters, and Chris's 20–40% spikes came from using all cores at once.
    pub bg_threads: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mic: true, system: true, lang: "en".into(), trail_ms: 800, max_s: 60, days: 30,
            port: 8421, browser: true, autostart: false,
            audio: false, beam: 4, live: true, threads: 0, music_skip: false,
            mic_dev: String::new(), sys_dev: String::new(), model: String::new(), bg: false, bg_threads: 2,
        }
    }
}

impl Settings {
    /// The beam width actually used: 1 (greedy) in background mode.
    pub fn eff_beam(&self) -> u32 { if self.bg { 1 } else { self.beam.max(1) } }
    /// Whether live partials run: never in background mode.
    pub fn eff_live(&self) -> bool { self.live && !self.bg }

    /// How many threads decoding may use. `threads` 0 means "every core", which on a 16-thread
    /// machine meant each finished segment burst across all 16 at once — Chris measured 20–40% CPU
    /// spikes, which is the opposite of what background mode is for. Decoding is cheap (measured:
    /// 3.6% of one core across 192 min of audio), so a couple of threads still run far faster than
    /// realtime and the burst is small enough to not notice.
    pub fn eff_threads(&self, cores: usize) -> usize {
        if self.bg { (self.bg_threads as usize).min(cores.max(1)) }
        else if self.threads > 0 { (self.threads as usize).min(cores.max(1)) }
        else { cores.max(1) }
    }
    pub fn load(path: &Path) -> Settings {
        match fs::read_to_string(path) {
            Ok(body) => Settings::load_from_str(&body),
            Err(_) => Settings::default(),
        }
    }

    pub fn load_from_str(body: &str) -> Settings {
        let mut s = Settings::default();
        for (k, v) in crate::store::parse_object(body) {
            match k.as_str() {
                "mic" => s.mic = v == "true",
                "system" => s.system = v == "true",
                "lang" => s.lang = v,
                "trail_ms" => s.trail_ms = v.parse().unwrap_or(800),
                "max_s" => s.max_s = v.parse().unwrap_or(60),
                "days" => s.days = v.parse().unwrap_or(30),
                "port" => s.port = v.parse().unwrap_or(8421),
                "browser" => s.browser = v == "true",
                "autostart" => s.autostart = v == "true",
                "audio" => s.audio = v == "true",
                "beam" => s.beam = v.parse().unwrap_or(4),
                "live" => s.live = v == "true",
                "threads" => s.threads = v.parse().unwrap_or(0),
                "music_skip" => s.music_skip = v == "true",
                "mic_dev" => s.mic_dev = v,
                "sys_dev" => s.sys_dev = v,
                "model" => s.model = v,
                "bg" => s.bg = v == "true",
                "bg_threads" => s.bg_threads = v.parse().unwrap_or(2).max(1),
                _ => {}
            }
        }
        s
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        fs::write(path, self.json())
    }

    pub fn json(&self) -> String {
        format!(
            "{{\"mic\":{},\"system\":{},\"lang\":{},\"trail_ms\":{},\"max_s\":{},\"days\":{},\"port\":{},\"browser\":{},\"autostart\":{},\"audio\":{},\"beam\":{},\"live\":{},\"threads\":{},\"music_skip\":{},\"mic_dev\":{},\"sys_dev\":{},\"model\":{},\"bg\":{},\"bg_threads\":{}}}",
            self.mic, self.system, crate::store::json_str(&self.lang), self.trail_ms, self.max_s, self.days, self.port, self.browser, self.autostart,
            self.audio, self.beam, self.live, self.threads, self.music_skip,
            crate::store::json_str(&self.mic_dev), crate::store::json_str(&self.sys_dev), crate::store::json_str(&self.model), self.bg, self.bg_threads
        )
    }

    /// Apply keys from a JSON object (as posted by the UI).
    pub fn merge(&mut self, obj: &[(String, String)]) {
        for (k, v) in obj {
            match k.as_str() {
                "mic" => self.mic = v == "true",
                "system" => self.system = v == "true",
                "lang" => if !v.is_empty() { self.lang = v.clone() },
                "trail_ms" => self.trail_ms = v.parse().unwrap_or(self.trail_ms),
                "max_s" => self.max_s = v.parse().unwrap_or(self.max_s),
                "days" => self.days = v.parse().unwrap_or(self.days),
                "port" => self.port = v.parse().unwrap_or(self.port),
                "browser" => self.browser = v == "true",
                "autostart" => self.autostart = v == "true",
                "audio" => self.audio = v == "true",
                "beam" => self.beam = v.parse().unwrap_or(self.beam).max(1),
                "live" => self.live = v == "true",
                "threads" => self.threads = v.parse().unwrap_or(self.threads),
                "music_skip" => self.music_skip = v == "true",
                "mic_dev" => self.mic_dev = v.clone(),
                "sys_dev" => self.sys_dev = v.clone(),
                "model" => self.model = v.clone(),
                "bg" => self.bg = v == "true",
                "bg_threads" => self.bg_threads = v.parse().unwrap_or(self.bg_threads).max(1),
                _ => {}
            }
        }
    }
}

pub struct SettingsStore {
    path: PathBuf,
    inner: RwLock<Settings>,
}

impl SettingsStore {
    pub fn new(dir: &Path) -> SettingsStore {
        let path = dir.join("settings.json");
        let loaded = Settings::load(&path);
        SettingsStore { path, inner: RwLock::new(loaded) }
    }
    pub fn get(&self) -> Settings { self.inner.read().unwrap().clone() }
    pub fn set(&self, obj: &[(String, String)]) -> Settings {
        let mut s = self.inner.write().unwrap();
        s.merge(obj);
        let _ = s.save(&self.path);
        s.clone()
    }
    pub fn replace(&self, s: Settings) {
        let mut g = self.inner.write().unwrap();
        *g = s;
        let _ = g.save(&self.path);
    }
}