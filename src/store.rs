// Append-only JSONL log + in-memory index. One file per day under <data>/log/.
// Audio segments live in <data>/audio/YYYY-MM-DD/.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{PathBuf};
use std::sync::RwLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub struct Entry {
    pub t: i64,      // unix seconds, segment start
    pub src: String, // "mic" | "system" | "file"
    pub dur: f32,    // seconds
    pub text: String,
    pub file: String, // relative path under <data>/audio
}

pub struct Store {
    pub dir: PathBuf,
    entries: RwLock<Vec<Entry>>,
    seq: AtomicUsize,
}

impl Store {
    pub fn new(dir: PathBuf) -> std::io::Result<Store> {
        fs::create_dir_all(dir.join("log"))?;
        fs::create_dir_all(dir.join("audio"))?;
        let s = Store { dir, entries: RwLock::new(Vec::new()), seq: AtomicUsize::new(0) };
        s.load_all();
        Ok(s)
    }

    fn load_all(&self) {
        let mut out = Vec::new();
        if let Ok(rd) = fs::read_dir(&self.dir.join("log")) {
            let mut files: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
            files.sort();
            for f in files {
                if let Ok(body) = fs::read_to_string(&f) {
                    for line in body.lines() {
                        if let Some(e) = parse_entry(line) { out.push(e); }
                    }
                }
            }
        }
        out.sort_by_key(|e| e.t);
        *self.entries.write().unwrap() = out;
    }

    pub fn count(&self) -> usize { self.entries.read().unwrap().len() }

    /// Append a finished segment. `pcm` is 16 kHz mono f32; the wav is written only when `audio` is on
    /// (v2 default: text-only — the JSONL is the single source of truth).
    pub fn push(&self, src: &str, start_ts: i64, pcm: &[f32], text: String, audio: bool) -> std::io::Result<Entry> {
        let day = ymd(start_ts);
        let mut file = String::new();
        if audio {
            let adir = self.dir.join("audio").join(&day);
            fs::create_dir_all(&adir)?;
            // unique per process run: timestamp + sequence (segments in the same second must not collide)
            let name = format!("{}-{}.wav", start_ts, self.seq.fetch_add(1, Ordering::Relaxed));
            fs::write(adir.join(&name), wav16k(pcm))?;
            file = format!("{day}/{name}");
        }
        let e = Entry {
            t: start_ts,
            src: src.to_string(),
            dur: pcm.len() as f32 / 16000.0,
            text,
            file,
        };
        let line = if e.file.is_empty() {
            format!("{{\"t\":{},\"src\":\"{}\",\"dur\":{:.2},\"text\":{}}}\n", e.t, e.src, e.dur, json_str(&e.text))
        } else {
            format!("{{\"t\":{},\"src\":\"{}\",\"dur\":{:.2},\"text\":{},\"file\":\"{}\"}}\n", e.t, e.src, e.dur, json_str(&e.text), e.file)
        };
        let mut f = OpenOptions::new().create(true).append(true).open(self.dir.join("log").join(format!("{day}.jsonl")))?;
        f.write_all(line.as_bytes())?;
        self.entries.write().unwrap().push(e.clone());
        Ok(e)
    }

    /// Append imported JSONL lines (export/import round-trip). Returns how many entries were added.
    pub fn import(&self, body: &str) -> usize {
        let mut added = 0;
        let mut by_day: std::collections::BTreeMap<String, String> = Default::default();
        for line in body.lines() {
            if line.trim().is_empty() { continue; }
            let Some(e) = parse_entry(line) else { continue };
            let mut out = line.trim().to_string();
            if !out.ends_with('}') { out.push('}'); }
            by_day.entry(ymd(e.t)).or_default().push_str(&out);
            by_day.entry(ymd(e.t)).or_default().push('\n');
            self.entries.write().unwrap().push(e);
            added += 1;
        }
        for (day, body) in by_day {
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(self.dir.join("log").join(format!("{day}.jsonl"))) {
                let _ = f.write_all(body.as_bytes());
            }
        }
        // keep the in-memory index sorted by time (imports are small)
        let mut w = self.entries.write().unwrap();
        w.sort_by_key(|e| e.t);
        added
    }

    /// Delete every wav under audio/ and detach the entries from their files. Returns files removed.
    pub fn delete_all_audio(&self) -> usize {
        let mut removed = 0;
        if let Ok(rd) = fs::read_dir(self.dir.join("audio")) {
            for day in rd.filter_map(|e| e.ok()) {
                if let Ok(files) = fs::read_dir(day.path()) {
                    for f in files.filter_map(|e| e.ok()) {
                        if f.path().extension().map(|e| e == "wav").unwrap_or(false) {
                            if fs::remove_file(f.path()).is_ok() { removed += 1; }
                        }
                    }
                }
            }
        }
        // Clearing the in-memory entries is not enough: the JSONL on disk still carries
        // "file":"...", so the next launch read it straight back and every entry pointed at a
        // wav that no longer existed. Rewrite the day files so deletion actually persists.
        let entries = {
            let mut w = self.entries.write().unwrap();
            for e in w.iter_mut() { e.file.clear(); }
            w.clone()
        };
        let mut by_day: std::collections::BTreeMap<String, Vec<Entry>> = std::collections::BTreeMap::new();
        for e in &entries { by_day.entry(ymd(e.t)).or_default().push(e.clone()); }
        for (day, es) in by_day {
            let mut out = String::new();
            for e in &es {
                out.push_str(&format!("{{\"t\":{},\"src\":{},\"dur\":{:.2},\"text\":{}}}\n",
                    e.t, json_str(&e.src), e.dur, json_str(&e.text)));
            }
            let _ = fs::write(self.dir.join("log").join(format!("{day}.jsonl")), out);
        }
        removed
    }

    /// (entries today, total text bytes, audio bytes on disk) — for the usage readout.
    pub fn usage(&self) -> (usize, usize, usize) {
        let today = ymd(now());
        let (mut n, mut text) = (0usize, 0usize);
        {
            let all = self.entries.read().unwrap();
            for e in all.iter() {
                if ymd(e.t) == today { n += 1; }
                text += e.text.len();
            }
        }
        let mut audio = 0u64;
        if let Ok(rd) = fs::read_dir(self.dir.join("audio")) {
            for day in rd.filter_map(|e| e.ok()) {
                if let Ok(files) = fs::read_dir(day.path()) {
                    for f in files.filter_map(|e| e.ok()) {
                        if let Ok(m) = f.metadata() { audio += m.len(); }
                    }
                }
            }
        }
        (n, text, audio as usize)
    }

    pub fn query(&self, q: &str, since: i64, limit: usize) -> Vec<Entry> {
        let needle = q.to_lowercase();
        let all = self.entries.read().unwrap();
        // newest first — the UI shows the live tail at the top, no scrolling to watch
        all.iter()
            .filter(|e| e.t >= since)
            .filter(|e| needle.is_empty() || e.text.to_lowercase().contains(&needle) || e.src.contains(&needle))
            .rev()
            .take(limit)
            .cloned()
            .collect()
    }

    /// Delete audio older than `days`. Text entries are never dropped: since v2 the JSONL line is
    /// the source of truth, and an entry whose wav was deleted used to vanish from the log page on
    /// the next restart (and "pruned N old files" was logged on every single start).
    pub fn prune(&self, days: i64) -> usize {
        let cutoff = now() - days * 86400;
        let mut removed = 0;
        let mut pruned: Vec<(String, String)> = Vec::new();
        if let Ok(rd) = fs::read_dir(self.dir.join("audio")) {
            for day in rd.filter_map(|e| e.ok()) {
                if !day.file_type().map(|t| t.is_dir()).unwrap_or(false) { continue; }
                if let Ok(files) = fs::read_dir(day.path()) {
                    for f in files.filter_map(|e| e.ok()) {
                        let meta = match f.metadata() { Ok(m) => m, Err(_) => continue };
                        let mt = meta.modified().ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
                        if mt < cutoff {
                            // remember which files went, so the JSONL can drop its reference too
                            if let Some(stem) = f.path().file_stem().map(|s| s.to_string_lossy().to_string()) {
                                pruned.push((day.path().file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), stem));
                            }
                            if fs::remove_file(f.path()).is_ok() { removed += 1; }
                        }
                    }
                }
            }
        }
        if removed > 0 { self.drop_audio_refs(&pruned); }
        removed
    }

    /// Clear `file` on entries whose wav is gone, and persist that to the JSONL. Without the
    /// rewrite the reference survives a restart and the UI offers audio that isn't there.
    fn drop_audio_refs(&self, pruned: &[(String, String)]) {
        let entries = {
            let mut w = self.entries.write().unwrap();
            for e in w.iter_mut() {
                if e.file.is_empty() { continue; }
                let gone = pruned.iter().any(|(day, stem)| {
                    e.file.starts_with(&format!("{day}/")) && e.file.ends_with(&format!("{stem}.wav"))
                });
                if gone { e.file.clear(); }
            }
            w.clone()
        };
        let mut by_day: std::collections::BTreeMap<String, Vec<Entry>> = std::collections::BTreeMap::new();
        for e in &entries { by_day.entry(ymd(e.t)).or_default().push(e.clone()); }
        for (day, es) in by_day {
            let mut out = String::new();
            for e in &es {
                if e.file.is_empty() {
                    out.push_str(&format!("{{\"t\":{},\"src\":{},\"dur\":{:.2},\"text\":{}}}\n", e.t, json_str(&e.src), e.dur, json_str(&e.text)));
                } else {
                    out.push_str(&format!("{{\"t\":{},\"src\":{},\"dur\":{:.2},\"text\":{},\"file\":{}}}\n",
                        e.t, json_str(&e.src), e.dur, json_str(&e.text), json_str(&e.file)));
                }
            }
            let _ = fs::write(self.dir.join("log").join(format!("{day}.jsonl")), out);
        }
    }
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn ymd(ts: i64) -> String {
    // days-from-epoch → y/m/d (Howard Hinnant civil_from_days), UTC
    let z = ts.div_euclid(86400) + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02}", y, m, d)
}

pub fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => {},
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Parse one JSONL log line. Uses serde_json, which was already a dependency — the previous
/// hand-rolled parser mis-handled escaped quotes and bare control characters, and this is the
/// one function that reads user-visible data off disk.
pub fn parse_entry(line: &str) -> Option<Entry> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let obj = v.as_object()?;
    let src = obj.get("src")?.as_str()?.to_string();
    if src.is_empty() { return None; }
    Some(Entry {
        t: obj.get("t").and_then(|x| x.as_i64()).unwrap_or(0),
        src,
        dur: obj.get("dur").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        text: obj.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        file: obj.get("file").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    })
}

/// 16 kHz mono 16-bit PCM wav.
pub fn wav16k(pcm: &[f32]) -> Vec<u8> {
    let mut o = Vec::with_capacity(44 + pcm.len() * 2);
    let dsize = (pcm.len() * 2) as u32;
    o.extend_from_slice(b"RIFF");
    o.extend_from_slice(&(dsize + 36).to_le_bytes());
    o.extend_from_slice(b"WAVEfmt ");
    o.extend_from_slice(&16u32.to_le_bytes());
    o.extend_from_slice(&1u16.to_le_bytes());   // PCM
    o.extend_from_slice(&1u16.to_le_bytes());   // mono
    o.extend_from_slice(&16000u32.to_le_bytes());
    o.extend_from_slice(&32000u32.to_le_bytes());
    o.extend_from_slice(&2u16.to_le_bytes());
    o.extend_from_slice(&16u16.to_le_bytes());
    o.extend_from_slice(b"data");
    o.extend_from_slice(&dsize.to_le_bytes());
    for s in pcm {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        o.extend_from_slice(&v.to_le_bytes());
    }
    o
}
/// Flat JSON object → (key, raw string value) pairs. Numbers and booleans come back as text.
pub fn parse_object(line: &str) -> Vec<(String, String)> {
    let b: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != '"' { i += 1; continue; }
        let mut j = i + 1;
        let mut key = String::new();
        while j < b.len() && b[j] != '"' { key.push(b[j]); j += 1 }
        let mut k = j + 1;
        while k < b.len() && b[k] != ':' { k += 1 }
        k += 1;
        while k < b.len() && b[k] == ' ' { k += 1 }
        let mut val = String::new();
        let mut quoted = false;
        if k < b.len() && b[k] == '"' {
            quoted = true;
            k += 1;
            while k < b.len() && b[k] != '"' {
                if b[k] == '\\' && k + 1 < b.len() { val.push(b[k + 1]); k += 2 } else { val.push(b[k]); k += 1 }
            }
        } else {
            while k < b.len() && b[k] != ',' && b[k] != '}' { val.push(b[k]); k += 1 }
        }
        out.push((key, val.trim().to_string()));
        i = if quoted { k + 1 } else { k };
    }
    out
}
