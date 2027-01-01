// System-tray icon: message-only window + Shell_NotifyIcon, right-click menu.
// Icon is drawn procedurally (32x32 BGRA) so the exe carries no image resource.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::path::PathBuf;
use crate::settings;

#[derive(Clone)]
pub struct Ctrl {
    pub paused: Arc<AtomicBool>,
    pub port: u16,
    pub settings: Arc<settings::SettingsStore>,
    pub data_dir: PathBuf,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::mem;
    use std::sync::atomic::Ordering;
    use std::sync::RwLock;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::CreateBitmap;
    use windows::Win32::UI::Shell::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::PCWSTR;

    const WM_TRAY: u32 = 0x8001; // WM_APP+1
    const IDM_OPEN: u32 = 101;
    const IDM_PAUSE: u32 = 102;
    const IDM_SETTINGS: u32 = 103;
    const IDM_DATA: u32 = 104;
    const IDM_AUTOSTART: u32 = 105;
    const IDM_QUIT: u32 = 106;
    const IDM_BG: u32 = 107;

    /// 32x32 BGRA, bottom-up: dark rounded tile, four accent bars, mic dot.
    fn icon_bits() -> (Vec<u8>, Vec<u8>) {
        let n = 32i32;
        let mut color = vec![0u8; (n * n * 4) as usize];
        // AND mask: 1 bpp, 4 bytes per row, all zero = fully visible
        let mut mask = vec![0u8; 128];
        let cx = 15.5f32;
        let bars = [(6i32, 10i32), (11, 20), (16, 26), (21, 16)];
        for y in 0..n {
            for x in 0..n {
                // rounded-rect tile: inside if within radius-4 corners
                let r = 6i32;
                let inside = x >= 1 && x < n - 1 && y >= 1 && y < n - 1
                    && !((x < 1 + r && y < 1 + r && (x - 1 - r) * (x - 1 - r) + (y - 1 - r) * (y - 1 - r) > r * r)
                        || (x > n - 2 - r && y < 1 + r && (x - (n - 2 - r)) * (x - (n - 2 - r)) + (y - 1 - r) * (y - 1 - r) > r * r)
                        || (x < 1 + r && y > n - 2 - r && (x - 1 - r) * (x - 1 - r) + (y - (n - 2 - r)) * (y - (n - 2 - r)) > r * r)
                        || (x > n - 2 - r && y > n - 2 - r && (x - (n - 2 - r)) * (x - (n - 2 - r)) + (y - (n - 2 - r)) * (y - (n - 2 - r)) > r * r));
                let mut b = 0x16u8;
                let mut g = 0x1bu8;
                let mut r_ = 0x22u8;
                let mut a = 0u8;
                if inside { a = 255; }
                if inside {
                    // bars centred vertically
                    for &(bx, bh) in bars.iter() {
                        let y0 = 16 - bh / 2;
                        let y1 = y0 + bh;
                        if x >= bx && x < bx + 3 && y >= y0 && y < y1 {
                            b = 0xff; g = 0xa6; r_ = 0x58; a = 255; // #58a6ff
                        }
                    }
                }
                let i = ((n - 1 - y) * n + x) as usize * 4; // bottom-up DIB
                color[i] = b; color[i + 1] = g; color[i + 2] = r_; color[i + 3] = a;
                let _ = cx; let _ = &mut mask;
            }
        }
        (color, mask)
    }

    fn make_icon() -> HICON {
        let (color, mask) = icon_bits();
        let hbm_color = unsafe { CreateBitmap(32, 32, 1, 32, Some(color.as_ptr() as *const _)) };
        let hbm_mask = unsafe { CreateBitmap(32, 32, 1, 1, Some(mask.as_ptr() as *const _)) };
        let ii = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: hbm_mask, hbmColor: hbm_color };
        unsafe { CreateIconIndirect(&ii).unwrap_or_default() }
    }

    fn open_browser(url: &str) {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(0x08000000)
            .spawn();
    }

    fn open_folder(p: &PathBuf) {
        let _ = std::process::Command::new("explorer").arg(p.to_string_lossy().as_ref()).spawn();
    }

    fn menu_text(id: u32, ctrl: &Ctrl) -> Vec<(u32, String, bool)> {
        let paused = ctrl.paused.load(Ordering::Relaxed);
        let s = ctrl.settings.get();
        vec![
            (IDM_OPEN, "Open minipipe".into(), false),
            (IDM_PAUSE, if paused { "Resume logging".into() } else { "Pause logging".into() }, paused),
            (IDM_BG, "Background mode".into(), s.bg),
            (IDM_SETTINGS, "Settings…".into(), false),
            (IDM_DATA, "Open data folder".into(), false),
            (IDM_AUTOSTART, "Start with Windows".into(), s.autostart),
            (IDM_QUIT, "Quit".into(), false),
        ]
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        let ctrl = get_ctrl(hwnd);
        match msg {
            WM_TRAY => {
                let m = lp.0 as u32;
                match m {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONUP => {
                        if m == WM_LBUTTONUP || m == WM_LBUTTONDBLCLK {
                            open_browser(&format!("http://127.0.0.1:{}", get_ctrl(hwnd).map(|c| c.port).unwrap_or(8421)));
                            return LRESULT(0);
                        }
                        let Some(ctrl) = ctrl else { return LRESULT(0) };
                        let port = ctrl.port;
                        let items = menu_text(IDM_OPEN, &ctrl);
                        let menu = unsafe { CreatePopupMenu() }.unwrap_or_default();
                        for (i, (id, text, checked)) in items.iter().enumerate() {
                            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
                            // MF_CHECKED was previously applied to IDM_PAUSE unconditionally, so
                            // "Pause logging" always looked ticked and "Start with Windows" never
                            // did. Honour the per-item flag the menu is built with instead.
                            let mut flags = MENU_ITEM_FLAGS(MF_STRING.0 | if *checked { MF_CHECKED.0 } else { 0 });
                            let _ = i;
                            unsafe { AppendMenuW(menu, flags, *id as usize, PCWSTR(wide.as_ptr())) };
                        }
                        unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
                        unsafe { SetForegroundWindow(hwnd) };
                        let cmd = unsafe { TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, 0, 0, hwnd, None) };
                        let _ = unsafe { DestroyMenu(menu) };
                        let cmd = cmd.0 as u32;
                        if cmd != 0 { command(cmd, &ctrl); }
                        return LRESULT(0);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                let Some(ctrl) = ctrl else { return unsafe { DefWindowProcW(hwnd, msg, wp, lp) } };
                let mut nid = NOTIFYICONDATAW::default();
                nid.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = hwnd;
                nid.uID = 1;
                nid.uFlags = NIF_MESSAGE;
                nid.uCallbackMessage = WM_TRAY;
                let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
                unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        }
    }

    fn command(id: u32, ctrl: &Ctrl) {
        match id {
            IDM_OPEN => open_browser(&format!("http://127.0.0.1:{}", ctrl.port)),
            IDM_SETTINGS => open_browser(&format!("http://127.0.0.1:{}/settings", ctrl.port)),
            IDM_DATA => open_folder(&ctrl.data_dir),
            IDM_PAUSE => {
                let p = !ctrl.paused.load(Ordering::Relaxed);
                ctrl.paused.store(p, Ordering::Relaxed);
                crate::logln!("tray: logging {}", if p { "paused" } else { "resumed" });
            }
            IDM_BG => {
                let mut s = ctrl.settings.get();
                s.bg = !s.bg;
                crate::logln!("tray: background mode {}", if s.bg { "on" } else { "off" });
                ctrl.settings.replace(s);
            }
            IDM_AUTOSTART => {
                let mut s = ctrl.settings.get();
                s.autostart = !s.autostart;
                crate::autostart_set(s.autostart);
                ctrl.settings.replace(s);
            }
            IDM_QUIT => std::process::exit(0),
            _ => {}
        }
    }

    // One global Ctrl, reached from the wndproc via the window's user data.
    static CTRL: RwLock<Option<Ctrl>> = RwLock::new(None);

    fn get_ctrl(_hwnd: HWND) -> Option<Ctrl> {
        CTRL.read().ok().and_then(|g| g.clone())
    }

    pub fn run(ctrl: Ctrl) {
        *CTRL.write().unwrap() = Some(ctrl.clone());
        unsafe {
            let hinst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default();
            let icon = make_icon();
            let cls = WNDCLASSEXW {
                cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_OWNDC,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst.into(),
                hIcon: icon,
                hIconSm: icon,
                lpszClassName: PCWSTR(std::ptr::null()),
                ..Default::default()
            };
            // class + window names must outlive the calls that use them
            let class_name: Vec<u16> = "minipipe.tray".encode_utf16().chain(std::iter::once(0)).collect();
            let win_name: Vec<u16> = "minipipe".encode_utf16().chain(std::iter::once(0)).collect();
            let cls = WNDCLASSEXW { lpszClassName: PCWSTR(class_name.as_ptr()), ..cls };
            let atom = RegisterClassExW(&cls);
            if atom == 0 { crate::logln!("tray: RegisterClassEx failed"); return; }

            let hwnd = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(win_name.as_ptr()),
                WINDOW_STYLE(0), 0, 0, 0, 0,
                Some(HWND_MESSAGE), None, Some(hinst.into()), None,
            ) { Ok(h) => h, Err(e) => { crate::logln!("tray: CreateWindowEx failed {e}"); return; } };

            let mut tip = [0u16; 128];
            for (i, c) in "minipipe - listening".encode_utf16().enumerate().take(127) { tip[i] = c; }
            let mut nid = NOTIFYICONDATAW::default();
            nid.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAY;
            nid.hIcon = icon;
            nid.szTip = tip;
            let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
            crate::logln!("tray: icon {}", if ok.as_bool() { "added" } else { "FAILED" });

            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                unsafe { TranslateMessage(&msg) };
                unsafe { DispatchMessageW(&msg) };
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn run(_ctrl: Ctrl) {}
}

pub use imp::run;