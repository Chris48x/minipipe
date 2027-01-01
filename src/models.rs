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
/// Pinned upstream commit. `main` moves, so a model that worked yesterday can silently be a
/// different file tomorrow — and it's executed as a neural net, not just read.
const PINNED_REV: &str = "c2e03f26";
/// Refuse anything bigger than this unzipped. The recognizers are 30–40 MB; 256 MB is a runaway.
const MAX_UNZIP_BYTES: u64 = 256 << 20;

pub fn install(d: &Path, name: &str) -> Result<String, String> {
    // Names come from the GitHub listing, but keep them to path-safe characters anyway: this is the
    // one place a remote string becomes a local file name.
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c)) {
        return Err("bad model name".into())
    }
    // The repo stores these gzipped; the UI shows and the disk keeps the unzipped name.
    let url_name = if name.ends_with(".gz") { name.to_string() } else { format!("{name}.gz") };
    // pinned commit, not `main`
    let url = format!("https://raw.githubusercontent.com/dkaraush/tinyasr/{PINNED_REV}/models/{url_name}");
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
        // A gzip bomb or a hostile upstream shouldn't be able to fill the disk.
        if n > MAX_UNZIP_BYTES {
            let _ = fs::remove_file(&part);
            return Err(format!("{name}: over {} MB after unzip, refusing", MAX_UNZIP_BYTES >> 20));
        }
    }
    drop(gz);
    if n == 0 { let _ = fs::remove_file(&part); return Err(format!("{name}: empty after unzip")) }

    // A .tpar is the paragraph model, not a recognizer; keep its real name.
    let final_name = name.trim_end_matches(".gz").to_string();
    let final_path = d.join(&final_name);
    fs::rename(&part, &final_path).map_err(|e| format!("{e}"))?;

    // Record the digest of what we actually downloaded. Upstream is pinned, but a file can still
    // change under us, and this makes it checkable after the fact rather than only at install.
    let got = fs::read(&final_path).unwrap_or_default();
    let _ = fs::write(d.join(format!("{final_name}.sha256")), sha256(&got).iter().map(|b| format!("{b:02x}")).collect::<String>());
    Ok(final_name)
}

/// SHA-256, hand-rolled: the exe has no crypto dependency and this is a checksum, not a signature.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h = [0x6a09e667u32, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 { msg.push(0); }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 { w[i] = u32::from_be_bytes([chunk[i*4], chunk[i*4+1], chunk[i*4+2], chunk[i*4+3]]); }
        for i in 16..64 {
            let s0 = w[i-15].rotate_right(7) ^ w[i-15].rotate_right(18) ^ (w[i-15] >> 3);
            let s1 = w[i-2].rotate_right(17) ^ w[i-2].rotate_right(19) ^ (w[i-2] >> 10);
            w[i] = w[i-16].wrapping_add(s0).wrapping_add(w[i-7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1); d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a); h[1] = h[1].wrapping_add(b); h[2] = h[2].wrapping_add(c); h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e); h[5] = h[5].wrapping_add(f); h[6] = h[6].wrapping_add(g); h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for i in 0..8 { out[i*4..i*4+4].copy_from_slice(&h[i].to_be_bytes()); }
    out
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sha256_matches_known_vectors() {
        // FIPS 180-4 test vectors. A hand-rolled hash is exactly the kind of thing that
        // looks right and is off by one rotation.
        let hex = |d: &[u8]| sha256(d).iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(hex(&b"a".repeat(55)), "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318");
        // 56 bytes is the length that forces an extra padding block — the classic off-by-one
        assert_eq!(hex(&b"a".repeat(56)), "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a");
        assert_eq!(hex(&b"a".repeat(64)), "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb");
    }
}
