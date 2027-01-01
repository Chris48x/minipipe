// Tiny std-only HTTP server: embedded UI (log + settings pages), JSON API, audio files.

use crate::settings::SettingsStore;
use crate::store::{json_str, now, ymd, Store};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Live partial transcripts, one slot per source; the VAD pump updates them while a
/// segment is still recording, the log page shows them dimmed.
#[derive(Default)]
pub struct Live {
    pub mic: Mutex<LiveSlot>,
    pub system: Mutex<LiveSlot>,
    pub file: Mutex<LiveSlot>,
}

#[derive(Clone, Default)]
pub struct LiveSlot { pub text: String, pub ts: i64, pub gen: u64, pub src: String }

pub struct WebCtx {
    pub store: Arc<Store>,
    pub set: Arc<SettingsStore>,
    pub paused: Arc<AtomicBool>,
    pub models: Arc<crate::models::Slot>,
    pub live: Arc<Live>,
    pub data: std::path::PathBuf,
    pub started: Instant,
}

pub fn serve(ctx: Arc<WebCtx>, ui: &'static str, settings_ui: &'static str, alpine: &'static str, css: &'static str, js: &'static str, theme: &'static str, scenes: &'static str, listener: std::net::TcpListener, status: Arc<AtomicUsize>) {
    crate::logln!("web: http://127.0.0.1:{}", listener.local_addr().map(|a| a.port()).unwrap_or(0));
    for s in listener.incoming() {
        let Ok(mut s) = s else { continue };
        let ctx = ctx.clone();
        let status = status.clone();
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        std::thread::spawn(move || { let _ = handle(&mut s, &ctx, port, ui, settings_ui, alpine, css, js, theme, scenes, &status); });
    }
}

fn handle(s: &mut std::net::TcpStream, ctx: &Arc<WebCtx>, port: u16, ui: &str, settings_ui: &str, alpine: &str, css: &str, js: &str, theme: &str, scenes: &str, status: &Arc<AtomicUsize>) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(8192);
    let mut tmp = [0u8; 8192];
    let req = loop {
        let n = s.read(&mut tmp)?;
        if n == 0 { return Ok(()); }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 65536 { break buf.clone(); }
    };
    let head = String::from_utf8_lossy(&req).to_string();
    let mut lines = head.lines();
    let request = lines.next().unwrap_or("").to_string();
    let mut parts = request.split(' ');
    let method = parts.next().unwrap_or("").to_string();
    let raw = parts.next().unwrap_or("/");
    let (path, qs) = match raw.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw.to_string(), String::new()),
    };

    // ---- Host/Origin checks ----
    // The server binds 127.0.0.1, but any web page you visit can still reach it: a
    // browser will happily fetch http://127.0.0.1:8421/api/delete_audio. Checking Host
    // rejects DNS-rebinding (a domain pointed at 127.0.0.1 resolves to us but sends a
    // Host we don't recognise); checking Origin rejects cross-site reads and writes.
    let mut host = String::new();
    let mut origin = String::new();
    for l in head.lines().skip(1) {
        let Some((k, v)) = l.split_once(':') else { continue };
        match k.trim().to_ascii_lowercase().as_str() {
            "host" => host = v.trim().to_string(),
            "origin" => origin = v.trim().to_string(),
            _ => {}
        }
    }
        let host_ok = host.is_empty()
        || ["127.0.0.1", "localhost", "[::1]"].iter().any(|h| host == *h || host.starts_with(&format!("{h}:")));
    if !host_ok {
        crate::logln!("ui: rejected request with Host {host:?}");
        return resp(s, "text/plain", b"bad host");
    }
    // Origin is sent by browsers on cross-site requests and on same-origin POSTs. Absent is
    // fine (curl, the tray, direct navigation); anything else must be us.
    if !origin.is_empty() && origin != "null" && origin != format!("http://127.0.0.1:{port}") && origin != format!("http://localhost:{port}") {
        crate::logln!("ui: rejected request from Origin {origin:?}");
        return resp(s, "text/plain", b"bad origin");
    }

    // ---- mutations are POST-only ----
    // GET is supposed to be safe, and a browser or an <img src> can trigger it. These four
    // change state, so they refuse GET outright.
    const MUTATIONS: [&str; 4] = ["/api/pause", "/api/prune", "/api/delete_audio", "/api/test"];
    if MUTATIONS.contains(&path.as_str()) && method != "POST" {
        return resp(s, "text/plain", b"use POST");
    }

    if path == "/" || path == "/index.html" {
        return resp(s, "text/html; charset=utf-8", ui.as_bytes());
    }
    if path == "/alpine.js" {
        // vendored Alpine 3.17.6, baked in with include_bytes — no CDN, so the UI works offline
        return resp(s, "text/javascript; charset=utf-8", alpine.as_bytes());
    }
    if path == "/app.css" {
        return resp(s, "text/css; charset=utf-8", css.as_bytes());
    }
    if path == "/scenes.js" {
        return resp(s, "text/javascript; charset=utf-8", scenes.as_bytes());
    }
    if path == "/theme.js" {
        return resp(s, "text/javascript; charset=utf-8", theme.as_bytes());
    }
    if path == "/app.js" {
        return resp(s, "text/javascript; charset=utf-8", js.as_bytes());
    }
    if path == "/settings" {
        return resp(s, "text/html; charset=utf-8", settings_ui.as_bytes());
    }
    if path == "/api/log" {
        let q = param(&qs, "q").unwrap_or_default();
        let since = param(&qs, "since").and_then(|v| v.parse::<i64>().ok()).unwrap_or(now() - 7 * 86400);
        let limit = param(&qs, "limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(500);
        let rows = ctx.store.query(&q, since, limit);
        let mut out = String::from("[");
        for (i, e) in rows.iter().enumerate() {
            if i > 0 { out.push(','); }
            let url = if e.file.is_empty() { "null".to_string() } else { json_str(&format!("/audio/{}", e.file)) };
            out.push_str(&format!("{{\"t\":{},\"src\":{},\"dur\":{:.2},\"text\":{},\"url\":{}}}",
                e.t, json_str(&e.src), e.dur, json_str(&e.text), url));
        }
        out.push(']');
        return resp(s, "application/json", out.as_bytes());
    }
    if path == "/api/live" {
        let mut out = String::from("{\"mic\":");
        out.push_str(&live_json(&ctx.live.mic));
        out.push_str(",\"system\":");
        out.push_str(&live_json(&ctx.live.system));
        out.push_str(",\"file\":");
        out.push_str(&live_json(&ctx.live.file));
        out.push('}');
        return resp(s, "application/json", out.as_bytes());
    }
    if path == "/api/settings" {
        if method == "POST" {
            let body = read_body(s, &req);
            let obj = crate::store::parse_object(&String::from_utf8_lossy(&body));
            let prev_bg = ctx.set.get().bg;
            let s2 = ctx.set.set(&obj);
            // The decoder thread pool is built when the model loads, so changing background mode
            // has to rebuild it — otherwise the toggle would only take effect after a restart,
            // and background mode would keep bursting across every core.
            if s2.bg != prev_bg {
                let want = s2.eff_threads(crate::cores());
                let mdir = crate::models::dir(&ctx.data);
                let cur = ctx.set.get().model.clone();
                match crate::models::load(&mdir, &cur, crate::VAD_MODEL, crate::ASR_MODEL, want) {
                    Ok(m) => { ctx.models.swap(m); crate::logln!("decoder threads now {want} (background mode {})", if s2.bg { "on" } else { "off" }); },
                    Err(e) => crate::logln!("decoder thread change failed: {e}"),
                }
            }
            crate::logln!("settings: {}", s2.json());
            return resp(s, "application/json", s2.json().as_bytes());
        }
        return resp(s, "application/json", ctx.set.get().json().as_bytes());
    }
    if path == "/api/pause" {
        let p = param(&qs, "on").map(|v| v == "1").unwrap_or(false);
        ctx.paused.store(p, Ordering::Relaxed);
        crate::logln!("ui: logging {}", if p { "paused" } else { "resumed" });
        return resp(s, "application/json", format!("{{\"paused\":{p}}}").as_bytes());
    }
    if path == "/api/prune" {
        let n = ctx.store.prune(ctx.set.get().days);
        return resp(s, "application/json", format!("{{\"removed\":{n}}}").as_bytes());
    }
    if path == "/api/delete_audio" {
        let n = ctx.store.delete_all_audio();
        crate::logln!("ui: deleted all audio ({n} files)");
        return resp(s, "application/json", format!("{{\"removed\":{n}}}").as_bytes());
    }
    if path == "/api/devices" {
        let mic = crate::capture::list_devices(1);
        let sys = crate::capture::list_devices(0);
        let mut out = String::from("{\"mic\":[");
        for (i, (id, name)) in mic.iter().enumerate() {
            if i > 0 { out.push(','); }
            out.push_str(&format!("{{\"id\":{},\"name\":{}}}", json_str(id), json_str(name)));
        }
        out.push_str("],\"system\":[");
        for (i, (id, name)) in sys.iter().enumerate() {
            if i > 0 { out.push(','); }
            out.push_str(&format!("{{\"id\":{},\"name\":{}}}", json_str(id), json_str(name)));
        }
        out.push_str("]}");
        return resp(s, "application/json", out.as_bytes());
    }
    if path == "/api/levels" {
        let body = format!("{{\"mic\":{:.4},\"system\":{:.4}}}",
            crate::capture::level_bits("mic"), crate::capture::level_bits("system"));
        return resp(s, "application/json", body.as_bytes());
    }
    if path == "/api/test" {
        // capture 3 s from the chosen device and run it through tinyasr right here
        let src = param(&qs, "src").unwrap_or_else(|| "mic".into());
        let conf = ctx.set.get();
        let (dataflow, loopback, dev) = if src == "system" { (0u32, true, conf.sys_dev.clone()) } else { (1, false, conf.mic_dev.clone()) };
        let pcm = crate::capture::capture_burst(dataflow, loopback, dev, 3);
        let text = if pcm.is_empty() {
            "(no audio captured — check the device and the level meter)".to_string()
        } else {
            match tinyasr::Transcription::new(&ctx.models.get(), &conf.lang, conf.eff_beam() as usize) {
                Ok(mut tr) => {
                    tr.push(&pcm);
                    tr.finish();
                    let mut out = String::new();
                    for words in tr {
                        for w in &words {
                            if !out.is_empty() && !w.join { out.push(' '); }
                            out.push_str(&w.text);
                        }
                    }
                    if out.trim().is_empty() { "(3 s captured, but no speech heard)".to_string() } else { out }
                }
                Err(e) => format!("transcribe failed: {e}"),
            }
        };
        return resp(s, "application/json", format!("{{\"text\":{}}}", json_str(&text)).as_bytes());
    }
    if path == "/api/models" {
        // Recognizers on disk, plus what GitHub has. `available` is empty if the network is down;
        // anything already installed still works.
        let mdir = crate::models::dir(&ctx.data);
        let inst: Vec<String> = crate::models::installed(&mdir).into_iter().map(|i| i.name).collect();
        let (avail, avail_err) = match crate::models::remote() {
            Ok(v) => (v, String::new()),
            Err(e) => (Vec::new(), e),
        };
        let items: Vec<String> = avail.iter().map(|r| {
            let short = r.name.trim_end_matches(".gz");
            format!("{{\"name\":{},\"mb\":{:.1},\"installed\":{}}}",
                json_str(short), r.size as f64 / 1e6, inst.contains(&short.to_string()))
        }).collect();
        let arr = |v: &[String]| format!("[{}]", v.iter().map(|n| json_str(n)).collect::<Vec<_>>().join(","));
        let body = format!("{{\"active\":{},\"installed\":{},\"available\":[{}],\"langs\":{},\"error\":{}}}",
            json_str(&ctx.set.get().model), arr(&inst), items.join(","), arr(&ctx.models.langs()),
            json_str(&avail_err));
        return resp(s, "application/json", body.as_bytes());
    }
    if path == "/api/models/install" && method == "POST" {
        // One click: fetch, unzip, load, switch. The lock swap means the worker and the capture
        // threads pick the new recognizer up on their next segment; nothing restarts.
        let name = param(&qs, "name").unwrap_or_default().trim().to_string();
        let mdir = crate::models::dir(&ctx.data);
        let out = match crate::models::install(&mdir, &name) {
            Ok(f) => f,
            Err(e) => return resp(s, "application/json", format!("{{\"ok\":false,\"error\":{}}}", json_str(&e)).as_bytes()),
        };
        let m = match crate::models::load(&mdir, &out, crate::VAD_MODEL, crate::ASR_MODEL,
                                          ctx.set.get().threads.max(1) as usize) {
            Ok(m) => m,
            Err(e) => return resp(s, "application/json", format!("{{\"ok\":false,\"error\":{}}}", json_str(&e)).as_bytes()),
        };
        let langs = m.langs().iter().map(|l| l.to_string()).collect::<Vec<_>>();
        ctx.models.swap(m);
        // Default the language to the first the new recognizer knows, so switching to e.g. fr-de
        // doesn't leave it asking for "en" and failing.
        let mut conf = ctx.set.get();
        if !langs.is_empty() && !langs.contains(&conf.lang) { conf.lang = langs[0].clone() }
        conf.model = out.clone();
        ctx.set.replace(conf);
        crate::logln!("minipipe: installed {out} (languages: {})", langs.join(", "));
        let body = format!("{{\"ok\":true,\"file\":{},\"langs\":[{}]}}",
            json_str(&out), langs.iter().map(|l| json_str(l)).collect::<Vec<_>>().join(","));
        return resp(s, "application/json", body.as_bytes());
    }
    if path == "/api/models/use" && method == "POST" {
        // Switch to an already-installed recognizer without re-downloading it.
        let name = param(&qs, "name").unwrap_or_default().trim().to_string();
        let mdir = crate::models::dir(&ctx.data);
        let m = match crate::models::load(&mdir, &name, crate::VAD_MODEL, crate::ASR_MODEL,
                                          ctx.set.get().threads.max(1) as usize) {
            Ok(m) => m,
            Err(e) => return resp(s, "application/json", format!("{{\"ok\":false,\"error\":{}}}", json_str(&e)).as_bytes()),
        };
        let langs = m.langs().iter().map(|l| l.to_string()).collect::<Vec<_>>();
        ctx.models.swap(m);
        let mut conf = ctx.set.get();
        if !langs.is_empty() && !langs.contains(&conf.lang) { conf.lang = langs[0].clone() }
        conf.model = name.clone();
        ctx.set.replace(conf);
        crate::logln!("minipipe: recognizer now {name} ({} languages)", langs.len());
        let body = format!("{{\"ok\":true,\"file\":{},\"langs\":[{}]}}",
            json_str(&name), langs.iter().map(|l| json_str(l)).collect::<Vec<_>>().join(","));
        return resp(s, "application/json", body.as_bytes());
    }
    if path == "/api/status" {
        let (today, text_bytes, audio_bytes) = ctx.store.usage();
        let st = |src: &str| crate::capture::state(src);
        let body = format!(
            "{{\"entries\":{},\"entries_today\":{},\"text_bytes\":{},\"audio_bytes\":{},\"audio_on\":{},\
             \"paused\":{},\"uptime_s\":{},\"speed_x\":{:.1},\"version\":{},\"threads\":{},\
             \"mic_state\":{},\"sys_state\":{}}}",
            status.load(Ordering::Relaxed), today, text_bytes, audio_bytes, ctx.set.get().audio,
            ctx.paused.load(Ordering::Relaxed), ctx.started.elapsed().as_secs(),
            crate::speed_x(), json_str(env!("CARGO_PKG_VERSION")), ctx.set.get().threads,
            st("mic"), st("system"));
        return resp(s, "application/json", body.as_bytes());
    }
    if path == "/api/logtail" {
        // last 50 lines of minipipe.log, for the diagnostics panel
        let path = ctx.store.dir.parent().map(|d| d.join("minipipe.log")).unwrap_or_else(|| std::path::PathBuf::from("minipipe.log"));
        let body = std::fs::read_to_string(&path).unwrap_or_else(|_| "(no log file)".to_string());
        let tail: Vec<&str> = body.lines().rev().take(50).collect();
        let mut out = String::new();
        for l in tail.iter().rev() {
            out.push_str(&json_str(l));
            out.push('\n');
        }
        return resp(s, "text/plain; charset=utf-8", out.as_bytes());
    }
    if path == "/api/export" {
        // every JSONL day, concatenated — one downloadable backup file
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(ctx.store.dir.join("log")) {
            let mut files: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
            files.sort();
            for f in files {
                if let Ok(body) = std::fs::read(&f) { out.extend_from_slice(&body); }
            }
        }
        let mut resp_buf = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Disposition: attachment; filename=\"minipipe-export-{}.jsonl\"\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            ymd(now()), out.len()).into_bytes();
        resp_buf.extend_from_slice(&out);
        s.write_all(&resp_buf)?;
        return Ok(());
    }
    if path == "/api/import" && method == "POST" {
        let body = read_body(s, &req);
        let n = ctx.store.import(&String::from_utf8_lossy(&body));
        return resp(s, "application/json", format!("{{\"added\":{n}}}").as_bytes());
    }
    if let Some(rel) = path.strip_prefix("/audio/") {
        if rel.contains("..") || rel.contains('\\') {
            return resp(s, "text/plain", b"bad path");
        }
        let full = ctx.store.dir.join("audio").join(rel);
        if let Ok(bytes) = std::fs::read(&full) {
            return resp(s, "audio/wav", &bytes);
        }
        return resp(s, "text/plain", b"not found");
    }
    resp(s, "text/plain", b"not found")
}

fn live_json(slot: &Mutex<LiveSlot>) -> String {
    let g = slot.lock().unwrap();
    format!("{{\"text\":{},\"ts\":{},\"src\":{}}}", json_str(&g.text), g.ts, json_str(&g.src))
}

/// Read the body of an already-header-parsed request.
fn read_body(s: &mut std::net::TcpStream, head: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(head).to_lowercase();
    let len: usize = text.lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let mut have = head.len();
    let mut out = head.to_vec();
    let mut tmp = [0u8; 8192];
    while have < len {
        match s.read(&mut tmp) { Ok(0) | Err(_) => break, Ok(n) => { out.extend_from_slice(&tmp[..n]); have += n; } }
    }
    out
}

fn param(qs: &str, key: &str) -> Option<String> {
    qs.split('&').find_map(|pair| {
        let mut it = pair.splitn(2, '=');
        match (it.next(), it.next()) {
            (Some(k), Some(v)) if k == key => Some(urldecode(v)),
            _ => None,
        }
    })
}

fn urldecode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => { out.push(hex(b[i + 1]) * 16 + hex(b[i + 2])); i += 3; }
            b'+' => { out.push(b' '); i += 1; }
            c => { out.push(c); i += 1; }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        b'A'..=b'F' => c - b'A' + 10,
        _ => 0,
    }
}

fn resp(s: &mut std::net::TcpStream, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len());
    s.write_all(head.as_bytes())?;
    s.write_all(body)?;
    Ok(())
}