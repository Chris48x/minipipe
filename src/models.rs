// One-click recognizers: list the tinyasr model files on GitHub, download one, unzip it into the
// data dir, and swap it in without a restart. The English model baked into the exe is the fallback,
// so a fresh install still transcribes offline until something better is fetched.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

/// The repo's `models/` folder. Listed live rather than hardcoded: the file names are not language
/// codes (`bg-sr-hr-bs-sl-mk`, `gu-bn-pa-si-or-as`), and a table here would rot the moment dkaraush
/// adds or renames one.
const API: &str = "https://api.github.com/repos/dkaraush/tinyasr/contents/models";
const UA: &str = "minipipe";

pub struct Remote {
    pub name: String,   // "fr-de.tzf.gz"
    pub size: u64,      // compressed bytes, as GitHub reports them
}

pub struct Installed {
    pub name: String,   // "fr-de.tzf" (unzipped, on disk)
    pub size: u64,
    pub langs: String,  // comma-separated, from the recognizer itself; empty if unreadable
}

/// The recognizer in use, behind a lock so Settings can swap it while the worker and the capture
/// threads hold their own `Arc`. `Models` is read-only by design, so cloning the inner `Arc` is free
/// and a decode in flight keeps using the old model until it finishes.
pub struct Slot {
    inner: RwLock<Arc<tinyasr::Models>>,
}

impl Slot {
    pub fn new(m: tinyasr::Models) -> Slot { Slot { inner: RwLock::new(Arc::new(m)) } }
    pub fn get(&self) -> Arc<tinyasr::Models> { self.inner.read().unwrap().clone() }
    pub fn swap(&self, m: tinyasr::Models) { *self.inner.write().unwrap() = Arc::new(m); }
    pub fn langs(&self) -> Vec<String> { self.get().langs().iter().map(|s| s.to_string()).collect() }
}

/// The models dir under the data dir, created on demand.
pub fn dir(data: &Path) -> PathBuf { let d = data.join("models"); let _ = fs::create_dir_all(&d); d }

/// Fetch the GitHub listing. Recognizers and the optional paragraph model only — the VAD is already
/// in the exe, and `tinylid` is a separate language-detection model minipipe doesn't use.
pub fn remote() -> Result<Vec<Remote>, String> {
    let body: serde_json::Value = ureq::get(API)
        .header("User-Agent", UA)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("GitHub: {e}"))?
        .into_body()
        .read_json()
        .map_err(|e| format!("GitHub listing: {e}"))?;
    let mut out = Vec::new();
    let Some(items) = body.as_array() else { return Err("unexpected GitHub response".into()) };
    for it in items {
        let Some(name) = it["name"].as_str() else { continue };
        let keep = name.ends_with(".tzf.gz") || name.ends_with(".tpar.gz");
        if !keep { continue }
        out.push(Remote { name: name.to_string(), size: it["size"].as_u64().unwrap_or(0) });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    if out.is_empty() { return Err("no models found in the repo".into()) }
    Ok(out)
}

/// Recognizers already on disk, newest first.
pub fn installed(d: &Path) -> Vec<Installed> {
    let mut out: Vec<Installed> = fs::read_dir(d)
        .map(|rd| rd.filter_map(|e| {
            let e = e.ok()?;
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".tzf") { return None }
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            Some(Installed { name, size, langs: String::new() })
        }).collect())
        .unwrap_or_default();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Download `name` (a `.tzf.gz` or `.tpar.gz`) and unzip it next to the others. Writes to a `.part`
/// file first and renames, so an interrupted download can't leave a half-written model that then
/// fails to load on every start. Returns the on-disk file name.
pub fn install(d: &Path, name: &str) -> Result<String, String> {
    // Names come from the GitHub listing, but keep them to path-safe characters anyway: this is the
    // one place a remote string becomes a local file name.
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c)) {
        return Err("bad model name".into())
    }
    // The repo stores these gzipped; the UI shows and the disk keeps the unzipped name.
    let url_name = if name.ends_with(".gz") { name.to_string() } else { format!("{name}.gz") };
    let url = format!("https://raw.githubusercontent.com/dkaraush/tinyasr/main/models/{url_name}");
    let mut resp = ureq::get(&url)
        .header("User-Agent", UA)
        .call()
        .map_err(|e| format!("download {name}: {e}"))?;

    let part = d.join(format!("{name}.part"));
    let mut gz = fs::File::create(&part).map_err(|e| format!("{e}"))?;
    let mut dec = flate2::read::GzDecoder::new(resp.body_mut().as_reader());
    let mut n = 0u64;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let k = dec.read(&mut buf).map_err(|e| format!("unzip {name}: {e}"))?;
        if k == 0 { break }
        gz.write_all(&buf[..k]).map_err(|e| format!("write {name}: {e}"))?;
        n += k as u64;
    }
    drop(gz);
    if n == 0 { let _ = fs::remove_file(&part); return Err(format!("{name}: empty after unzip")) }

    // A .tpar is the paragraph model, not a recognizer; keep its real name.
    let final_name = name.trim_end_matches(".gz").to_string();
    fs::rename(&part, d.join(&final_name)).map_err(|e| format!("{e}"))?;
    Ok(final_name)
}

/// The embedded VAD as a real file, so `load_file` can take a path for both halves. Written once;
/// the exe's copy is authoritative and this is just a scratch copy.
fn vad_file(d: &Path, vad: &[u8]) -> PathBuf {
    let p = d.join("silero_vad.onnx");
    if !p.exists() { let _ = fs::write(&p, vad); }
    p
}

/// Load a recognizer from the models dir, falling back to the baked-in bytes when `name` is empty or
/// the file is missing. `vad` is always the built-in one.
pub fn load(d: &Path, name: &str, vad: &[u8], fallback_asr: &[u8], threads: usize) -> Result<tinyasr::Models, String> {
    let vp = vad_file(d, vad);
    let mut m = if name.is_empty() {
        tinyasr::Models::load(tinyasr::Files { asr: fallback_asr, vad }).map_err(|e| e.to_string())?
    } else {
        match tinyasr::Models::load_file(d.join(name), &vp) {
            Ok(m) => m,
            // A missing or half-written file shouldn't wedge the app: fall back to the built-in model.
            Err(e) => {
                eprintln!("minipipe: {name}: {e} — using the built-in model");
                tinyasr::Models::load(tinyasr::Files { asr: fallback_asr, vad }).map_err(|e| e.to_string())?
            }
        }
    };
    let mut m = m;
    m.set_threads(threads);
    // Paragraphing is optional and off by default; use it if it was downloaded.
    let tpar = d.join("tinypar.tpar");
    if tpar.exists() { let _ = m.set_para_file(Some(tpar.as_path())); }
    Ok(m)
}

/// The languages of whatever is loaded, for the settings dropdown.
pub fn langs_of(d: &Path, name: &str, vad: &[u8], fallback_asr: &[u8]) -> Vec<String> {
    let vp = vad_file(d, vad);
    let m = if name.is_empty() {
        tinyasr::Models::load(tinyasr::Files { asr: fallback_asr, vad })
    } else {
        tinyasr::Models::load_file(d.join(name), &vp)
    };
    match m { Ok(m) => m.langs().iter().map(|s| s.to_string()).collect(), Err(_) => Vec::new() }
}
