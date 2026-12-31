// Audio sources. Windows: WASAPI — default capture endpoint (mic) and default render
// endpoint opened in loopback mode (everything you hear), or a chosen device by id.
// Both converted to mono f32 @ 16 kHz and pushed to `tx` in ~300 ms blocks.
// Also publishes a live input-level peak per source (for the settings page) and a
// per-source state (off / starting / streaming / failed). Other platforms: no capture.

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
#[cfg(not(windows))]
use std::sync::mpsc::Sender;
#[cfg(not(windows))]
use std::thread;

pub const ST_OFF: u8 = 0;
pub const ST_STARTING: u8 = 1;
pub const ST_STREAMING: u8 = 2;
pub const ST_FAILED: u8 = 3;

/// Live peak level (f32 bits) + state per source, read by the web UI.
pub static MIC_LEVEL: AtomicU32 = AtomicU32::new(0);
pub static SYS_LEVEL: AtomicU32 = AtomicU32::new(0);
pub static MIC_STATE: AtomicU8 = AtomicU8::new(ST_OFF);
pub static SYS_STATE: AtomicU8 = AtomicU8::new(ST_OFF);

pub fn level_bits(src: &str) -> f32 {
    let a = if src == "mic" { &MIC_LEVEL } else { &SYS_LEVEL };
    f32::from_bits(a.load(Ordering::Relaxed))
}
pub fn state(src: &str) -> u8 {
    let a = if src == "mic" { &MIC_STATE } else { &SYS_STATE };
    a.load(Ordering::Relaxed)
}

/// Box-average resample — plenty good for speech.
pub fn resample(src: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || src.is_empty() { return src.to_vec(); }
    let ratio = from as f64 / to as f64;
    let n = (src.len() as f64 / ratio).ceil() as usize;
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let s = (k as f64 * ratio) as usize;
        let e = (((k + 1) as f64 * ratio) as usize).min(src.len());
        if s >= e { out.push(0.0); continue; }
        out.push(src[s..e].iter().sum::<f32>() / (e - s) as f32);
    }
    out
}

#[cfg(windows)]
pub use imp::{start_mic, start_system, list_devices, list_sessions, capture_burst};
#[cfg(not(windows))]
pub fn start_mic(_quit: std::sync::Arc<std::sync::atomic::AtomicBool>, _dev: String, _tx: Sender<(String, Vec<f32>)>) -> thread::JoinHandle<()> { thread::spawn(|| {}) }
#[cfg(not(windows))]
pub fn start_system(_quit: std::sync::Arc<std::sync::atomic::AtomicBool>, _dev: String, _tx: Sender<(String, Vec<f32>)>) -> thread::JoinHandle<()> { thread::spawn(|| {}) }
#[cfg(not(windows))]
pub fn list_devices(_dataflow: u32) -> Vec<(String, String)> { Vec::new() }
#[cfg(not(windows))]
pub fn list_sessions() -> Vec<(u32, String, String, bool)> { Vec::new() }
#[cfg(not(windows))]
pub fn capture_burst(_dataflow: u32, _loopback: bool, _dev: String, _secs: u32) -> Vec<f32> { Vec::new() }

#[cfg(windows)]
mod imp {
    use super::{resample, MIC_LEVEL, SYS_LEVEL, MIC_STATE, SYS_STATE};
    use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
    use std::sync::mpsc::Sender;
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_ACCESS_RIGHTS};
    use windows::core::{GUID, Interface};

    const CLSID_MMDeviceEnumerator: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
    const BUFFERFLAG_SILENT: u32 = 2;

    fn enumerator() -> Option<IMMDeviceEnumerator> {
        unsafe { CoCreateInstance(&CLSID_MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()
    }

    /// Render audio sessions: (pid, display name, exe name, actively playing?).
    /// One row per app that has ever played audio in this logon session; `active` is what
    /// matters for the per-app system-audio picker.
    pub fn list_sessions() -> Vec<(u32, String, String, bool)> {
        // web-server threads call this directly; COM must be initialised on the calling thread
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let Some(en) = enumerator() else { return Vec::new() };
        let Ok(dev) = unsafe { en.GetDefaultAudioEndpoint(EDataFlow(0), ERole(0)) }
            .or_else(|_| unsafe { en.GetDefaultAudioEndpoint(EDataFlow(0), ERole(1)) }) else { return Vec::new() };
        let Ok(mgr) = (unsafe { dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else { return Vec::new() };
        let Ok(enumr) = (unsafe { mgr.GetSessionEnumerator() }) else { return Vec::new() };
        let n = unsafe { enumr.GetCount() }.unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..n {
            let Ok(ctrl) = (unsafe { enumr.GetSession(i) }) else { continue };
            let Ok(ctrl2) = (unsafe { ctrl.cast::<IAudioSessionControl2>() }) else { continue };
            let pid = unsafe { ctrl2.GetProcessId() }.unwrap_or(0);
            if pid == 0 { continue; }
            let active = matches!(unsafe { ctrl.GetState() }, Ok(s) if s.0 == 1 /* AudioSessionStateActive */);
            let name = unsafe { ctrl.GetDisplayName() }.map(|p| unsafe { p.to_string() }.unwrap_or_default()).unwrap_or_default();
            let exe = process_name(pid);
            // skip the system-sounds session and bare svchost-type noise with no name
            if name.is_empty() && exe.is_empty() { continue; }
            out.push((pid, if name.is_empty() { exe.clone() } else { name }, exe, active));
        }
        out
    }

    /// Executable base name of a pid ("spotify.exe"), "" if it can't be read.
    fn process_name(pid: u32) -> String {
        let h = match unsafe { OpenProcess(PROCESS_ACCESS_RIGHTS(0x1000 /* PROCESS_QUERY_LIMITED_INFORMATION */), false, pid) } {
            Ok(h) => h,
            Err(_) => return String::new(),
        };
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let r = unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), windows::core::PWSTR(buf.as_mut_ptr()), &mut len) };
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(h) };
        if r.is_err() { return String::new(); }
        let s = String::from_utf16_lossy(&buf[..len as usize]);
        s.rsplit(['\\', '/']).next().unwrap_or(&s).to_string()
    }

    fn friendly_name(dev: &IMMDevice) -> String {
        let store: IPropertyStore = match unsafe { dev.Activate(CLSCTX_ALL, None) } {
            Ok(s) => s,
            Err(_) => return String::new(),
        };
        let v = match unsafe { store.GetValue(&PKEY_Device_FriendlyName) } {
            Ok(v) => v,
            Err(_) => return String::new(),
        };
        // Real Windows PROPVARIANT: value union at offset 0 (pwszVal for VT_LPWSTR), vt at
        // offset 8. windows-rs models it vt-first, so its `pwszVal` field actually reads the
        // real vt — read the raw bytes instead (this is why every device used to come back
        // nameless).
        #[repr(C)]
        struct Raw { ptr: *const u16, vt: u16, _reserved: [u16; 3] }
        let raw = unsafe { &*(std::ptr::addr_of!(v) as *const Raw) };
        if raw.vt != 30 /* VT_LPWSTR */ || raw.ptr.is_null() { return String::new(); }
        unsafe { windows::core::PWSTR(raw.ptr as *mut u16).to_string() }.unwrap_or_default()
    }

    /// (device id, friendly name) for every active endpoint of `dataflow` (1 = capture, 0 = render).
    pub fn list_devices(dataflow: u32) -> Vec<(String, String)> {
        // called from web-server threads, which have no COM apartment of their own
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let Some(en) = enumerator() else { return Vec::new() };
        let coll = match unsafe { en.EnumAudioEndpoints(EDataFlow(dataflow as i32), DEVICE_STATE_ACTIVE) } {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        let n = unsafe { coll.GetCount() }.unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..n {
            let dev = match unsafe { coll.Item(i) } { Ok(d) => d, Err(_) => continue };
            let id = unsafe { dev.GetId() }.ok().and_then(|p| unsafe { p.to_string().ok() }).unwrap_or_default();
            let name = friendly_name(&dev);
            if !id.is_empty() { out.push((id, if name.is_empty() { "device".into() } else { name })); }
        }
        out
    }

    fn pick_device(en: &IMMDeviceEnumerator, dataflow: u32, dev_id: &str) -> Option<IMMDevice> {
        if !dev_id.is_empty() {
            // match by id string over the active endpoints (no reliance on GetEndpointByID's ABI)
            if let Ok(coll) = unsafe { en.EnumAudioEndpoints(EDataFlow(dataflow as i32), DEVICE_STATE_ACTIVE) } {
                let n = unsafe { coll.GetCount() }.unwrap_or(0);
                for i in 0..n {
                    let dev = match unsafe { coll.Item(i) } { Ok(d) => d, Err(_) => continue };
                    let id = unsafe { dev.GetId() }.ok().and_then(|p| unsafe { p.to_string().ok() }).unwrap_or_default();
                    if id == dev_id { return Some(dev); }
                }
            }
            crate::logln!("capture: device {dev_id} not found, falling back to default");
        }
        // eConsole first (what cpal uses), eMultimedia as a fallback
        match unsafe { en.GetDefaultAudioEndpoint(EDataFlow(dataflow as i32), ERole(0)) }
            .or_else(|_| unsafe { en.GetDefaultAudioEndpoint(EDataFlow(dataflow as i32), ERole(1)) })
        {
            Ok(d) => Some(d),
            Err(_) => None,
        }
    }

    pub fn start_mic(quit: Arc<AtomicBool>, dev: String, tx: Sender<(String, Vec<f32>)>) -> thread::JoinHandle<()> {
        MIC_STATE.store(super::ST_STARTING, Ordering::Relaxed);
        thread::spawn(move || run(1, false, dev, quit, tx, &MIC_LEVEL, &MIC_STATE, "mic"))
    }
    /// System audio = WASAPI loopback of the default render endpoint, attributed per app:
    /// each block carries the name of the single actively-playing app as its source override,
    /// or "system" when several apps play at once (that genuinely is the mix), and blocks from
    /// silent periods are dropped.
    pub fn start_system(quit: Arc<AtomicBool>, dev: String, tx: Sender<(String, Vec<f32>)>) -> thread::JoinHandle<()> {
        SYS_STATE.store(super::ST_STARTING, Ordering::Relaxed);
        thread::spawn(move || run(0, true, dev, quit, tx, &SYS_LEVEL, &SYS_STATE, "system"))
    }

    fn run(dataflow: u32, loopback: bool, dev_id: String, quit: Arc<AtomicBool>, tx: Sender<(String, Vec<f32>)>,
           level: &AtomicU32, state: &AtomicU8, name: &str) {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_err() { crate::logln!("capture[{name}]: CoInitializeEx {hr}"); state.store(super::ST_FAILED, Ordering::Relaxed); return; }
        let Some(en) = enumerator() else { crate::logln!("capture[{name}]: no enumerator"); state.store(super::ST_FAILED, Ordering::Relaxed); return };
        let Some(dev) = pick_device(&en, dataflow, &dev_id) else {
            crate::logln!("capture[{name}]: no endpoint (dataflow={dataflow})"); state.store(super::ST_FAILED, Ordering::Relaxed); return;
        };
        let id = unsafe { dev.GetId() }.ok().and_then(|p| unsafe { p.to_string().ok() }).unwrap_or_else(|| "?".to_string());
        let fname = friendly_name(&dev);
        crate::logln!("capture[{name}]: {fname} ({id}) loopback={loopback}");
        let client: IAudioClient = match unsafe { dev.Activate(CLSCTX_ALL, None) } {
            Ok(c) => c,
            Err(e) => { crate::logln!("capture[{name}]: activate: {e}"); state.store(super::ST_FAILED, Ordering::Relaxed); return; }
        };
        let flags = if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };

        // The device's own mix format, taken before Initialize and handed to it — a null format is E_POINTER.
        let mixp = match unsafe { client.GetMixFormat() } {
            Ok(p) if !p.is_null() => p,
            _ => { crate::logln!("capture[{name}]: no mix format"); state.store(super::ST_FAILED, Ordering::Relaxed); return; }
        };
        let mix = unsafe { *mixp };
        let (rate0, ch0, bits0) = (mix.nSamplesPerSec, mix.nChannels, mix.wBitsPerSample);
        let tag = mix.wFormatTag; // copy out: WAVEFORMATEX is packed, no field references allowed
        crate::logln!("capture[{name}]: mix format {rate0} Hz {ch0} ch {bits0} bit tag={tag}");

        let mut inited = unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200_000, 0, mixp, None) };
        if inited.is_err() {
            inited = unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, std::ptr::null(), None) };
        }
        if let Err(e) = inited { crate::logln!("capture[{name}]: initialize: {e}"); state.store(super::ST_FAILED, Ordering::Relaxed); return; }

        let cap: IAudioCaptureClient = match unsafe { client.GetService() } {
            Ok(c) => c,
            Err(e) => { crate::logln!("capture[{name}]: capture client: {e}"); state.store(super::ST_FAILED, Ordering::Relaxed); return; }
        };
        if let Err(e) = unsafe { client.Start() } { crate::logln!("capture[{name}]: start: {e}"); state.store(super::ST_FAILED, Ordering::Relaxed); return; }
        state.store(super::ST_STREAMING, Ordering::Relaxed);
        crate::logln!("capture[{name}]: streaming");

        let rate = rate0.max(1);
        let chans = ch0.max(1) as usize;
        let bps = (bits0.max(8) / 8) as usize;
        let mut acc: Vec<f32> = Vec::new();
        let mut carry: Vec<f32> = Vec::new();
        let block = 5120usize; // 320 ms @ 16k, multiple of the 512-sample VAD chunk
        let mut idle = Instant::now();
        let mut last_level = Instant::now();
        let mut peak = 0f32;
        // per-app attribution: which app sessions are actively playing, re-checked every 500 ms
        let mut last_app_check = Instant::now();
        let mut active: Vec<String> = Vec::new();

        while !quit.load(Ordering::Relaxed) {
            let mut got = false;
            loop {
                let np = match unsafe { cap.GetNextPacketSize() } { Ok(n) => n, Err(_) => break };
                if np == 0 { break; }
                let mut ptr: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut bflags = 0u32;
                if unsafe { cap.GetBuffer(&mut ptr, &mut frames, &mut bflags, None, None) }.is_err() { break; }
                if frames > 0 && !ptr.is_null() {
                    let n = frames as usize * chans * bps;
                    let raw = unsafe { std::slice::from_raw_parts(ptr, n) };
                    let buf = convert(raw, chans, bits0, bflags & BUFFERFLAG_SILENT != 0);
                    for &s in buf.iter() { let a = s.abs(); if a > peak { peak = a; } }
                    carry.extend_from_slice(&resample(&buf, rate, 16000));
                    got = true;
                }
                let _ = unsafe { cap.ReleaseBuffer(frames) };
                if frames == 0 { break; }
            }
            // level meter: publish the peak ~4×/s, decaying when nothing arrives
            if last_level.elapsed() >= Duration::from_millis(250) {
                let v = if got { peak } else { 0.0 };
                level.store(v.to_bits(), Ordering::Relaxed);
                peak = 0.0;
                last_level = Instant::now();
            }
            if !got {
                if idle.elapsed() < Duration::from_millis(250) {
                    thread::sleep(Duration::from_millis(25));
                    continue;
                }
            }
            idle = Instant::now();
            if loopback && last_app_check.elapsed() >= Duration::from_millis(500) {
                last_app_check = Instant::now();
                let mut labels: Vec<String> = Vec::new();
                for (_, nm, exe, on) in list_sessions() {
                    if !on { continue; }
                    let label = if !nm.is_empty() { nm } else { exe.trim_end_matches(".exe").to_string() };
                    if label.is_empty() { continue; }
                    if !labels.iter().any(|l| l.eq_ignore_ascii_case(&label)) { labels.push(label); }
                }
                active = labels;
            }
            let tag;
            if loopback {
                if active.is_empty() {
                    // nothing is playing: drop what we pulled so silence never reaches the VAD
                    acc.clear();
                    carry.clear();
                    continue;
                }
                tag = if active.len() == 1 { active[0].clone() } else { "system".to_string() };
            } else {
                tag = String::new(); // mic: source_thread keeps its own "mic" label
            }
            acc.extend_from_slice(&carry);
            carry.clear();
            while acc.len() >= block {
                let chunk: Vec<f32> = acc.drain(..block).collect();
                if tx.send((tag.clone(), chunk)).is_err() { break; }
            }
        }
        level.store((0f32).to_bits(), Ordering::Relaxed);
        if quit.load(Ordering::Relaxed) { state.store(super::ST_OFF, Ordering::Relaxed); }
        crate::logln!("capture[{name}]: stopped");
    }

    /// Capture `secs` of audio from one device and hand it back — the settings "Test" button.
    pub fn capture_burst(dataflow: u32, loopback: bool, dev_id: String, secs: u32) -> Vec<f32> {
        let (tx, rx): (std::sync::mpsc::Sender<(String, Vec<f32>)>, std::sync::mpsc::Receiver<(String, Vec<f32>)>) = std::sync::mpsc::channel();
        let quit = Arc::new(AtomicBool::new(false));
        let q2 = quit.clone();
        let h = thread::spawn(move || run(dataflow, loopback, dev_id, q2, tx, &AtomicU32::new(0), &AtomicU8::new(0), "test"));
        let mut out: Vec<f32> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(secs as u64);
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok((_, b)) => out.extend_from_slice(&b),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                _ => {}
            }
        }
        quit.store(true, Ordering::Relaxed);
        let _ = h.join();
        out.truncate(out.len().min(16000 * secs as usize));
        out
    }

    /// Device-mix bytes → mono f32: 32-bit float, or 32/24/16-bit integer (packed 24-in-32 included).
    fn convert(raw: &[u8], chans: usize, bits: u16, silent: bool) -> Vec<f32> {
        if silent { return vec![0.0; raw.len() / (bits as usize / 8).max(1)]; }
        let mut out: Vec<f32> = Vec::with_capacity(raw.len() / (bits as usize / 8).max(1));
        match bits {
            32 => out.extend(raw.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))),
            24 => out.extend(raw.chunks_exact(3).map(|c| (i32::from_le_bytes([c[0], c[1], c[2], 0]) >> 8) as f32 / 8388608.0)),
            _ => out.extend(raw.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)),
        }
        if chans <= 1 { return out; }
        out.chunks(chans).map(|f| f.iter().sum::<f32>() / chans as f32).collect()
    }
}