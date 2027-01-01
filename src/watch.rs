//! Looks for updates in the background: a small program without a window that starts with
//! Windows, asks GitHub every few hours and tells when something is new. It installs nothing.
//! While it is on, `Software\WikiHub\Updates` is 1, and the other programs stop asking by themselves.
use crate::catalog::{self, newer, Source, Tool};
use crate::local::{self, Installed};
use crate::settings::{self, t};
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::Duration;
use windows_sys::core::w;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: *const u16 = w!("WikiHubWatch");
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const OURS: &str = "Software\\WikiHub";
const EVERY: Duration = Duration::from_secs(6 * 3600);
/// Without internet, for example right after the start of Windows.
const AGAIN: Duration = Duration::from_secs(10 * 60);
const TRAY: u32 = WM_APP + 1;
const NEWS: u32 = WM_APP + 2;
const OPEN: usize = 1;
const END: usize = 2;

/// Programs with a newer version, as "Name 1.2.3".
fn updates(tools: &[Tool], installed: &[Installed]) -> Vec<String> {
    tools.iter().filter(|t| local::find(installed, &t.name).is_some_and(|i| newer(&t.version, &i.version))).map(|t| format!("{} {}", t.name, t.version)).collect()
}

/// Turns the watch on or off, also for the next start of Windows. Only an installed WikiHub
/// does this, a copy in some folder leaves the computer alone.
pub fn set(on: bool) {
    let user = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let Ok(exe) = std::env::current_exe() else { return };
    if !exe.parent().is_some_and(|d| d.join("unins000.exe").is_file()) {
        return;
    }
    let (run, ours) = (user.create_subkey(RUN), user.create_subkey(OURS));
    let (Ok((run, _)), Ok((ours, _))) = (run, ours) else { return };
    if on {
        let _ = run.set_value("WikiHub", &format!("\"{}\" --background", exe.display()));
        let _ = ours.set_value("Updates", &1u32);
        if window().is_null() {
            let _ = std::process::Command::new(exe).arg("--background").spawn();
        }
    } else {
        let _ = run.delete_value("WikiHub");
        let _ = ours.delete_value("Updates");
        stop();
    }
}

fn window() -> HWND {
    unsafe { FindWindowW(CLASS, std::ptr::null()) }
}

/// Ends the watch, so that its file can be replaced.
pub fn stop() {
    let w = window();
    if !w.is_null() {
        unsafe { PostMessageW(w, WM_CLOSE, 0, 0) };
        for _ in 0..50 {
            if window().is_null() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

static NEW: Mutex<Vec<String>> = Mutex::new(Vec::new());
static HERE: AtomicIsize = AtomicIsize::new(0);

pub fn run() {
    if !window().is_null() {
        return;
    }
    settings::speak(settings::load().german);
    unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(handle), lpszClassName: CLASS, ..std::mem::zeroed() };
        RegisterClassW(&class);
        let w = CreateWindowExW(0, CLASS, w!("WikiHub updates"), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
        if w.is_null() {
            return;
        }
        HERE.store(w as isize, SeqCst);
        std::thread::spawn(look);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        let d = tray(w);
        Shell_NotifyIconW(NIM_DELETE, &d);
    }
}

fn look() {
    // The start of Windows is busy enough.
    std::thread::sleep(Duration::from_secs(std::env::var("WIKIHUB_WAIT").ok().and_then(|s| s.parse().ok()).unwrap_or(30)));
    loop {
        let wait = match catalog::load(&Source::github()) {
            Ok(l) => {
                settings::keep_list(&l);
                *NEW.lock().unwrap() = updates(&l, &local::all());
                unsafe { PostMessageW(HERE.load(SeqCst) as HWND, NEWS, 0, 0) };
                EVERY
            }
            Err(_) => AGAIN,
        };
        std::thread::sleep(wait);
    }
}

fn tray(w: HWND) -> NOTIFYICONDATAW {
    let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    (d.hWnd, d.uID) = (w, 1);
    d
}

fn put(to: &mut [u16], s: &str) {
    let room = to.len() - 1;
    to.iter_mut().zip(s.encode_utf16().take(room).chain([0])).for_each(|(a, b)| *a = b);
}

fn headline(n: usize) -> String {
    if n == 1 { t("1 Update ist da", "1 update is there").into() } else { format!("{n} {}", t("Updates sind da", "updates are there")) }
}

/// Shows the sign beside the clock while there are updates, and says each set of them once.
unsafe fn tell(w: HWND) {
    let new = NEW.lock().unwrap().clone();
    let mut d = tray(w);
    if new.is_empty() {
        Shell_NotifyIconW(NIM_DELETE, &d);
        return;
    }
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = TRAY;
    let exe: Vec<u16> = std::env::current_exe().unwrap_or_default().to_string_lossy().encode_utf16().chain([0]).collect();
    windows_sys::Win32::UI::Shell::ExtractIconExW(exe.as_ptr(), 0, std::ptr::null_mut(), &mut d.hIcon, 1);
    put(&mut d.szTip, &format!("WikiHub: {}", headline(new.len())));
    if Shell_NotifyIconW(NIM_ADD, &d) == 0 {
        Shell_NotifyIconW(NIM_MODIFY, &d);
    }
    if settings::last_told() != new {
        settings::keep_told(&new);
        d.uFlags |= NIF_INFO;
        d.dwInfoFlags = NIIF_INFO;
        put(&mut d.szInfoTitle, &headline(new.len()));
        put(&mut d.szInfo, &new.join(", "));
        Shell_NotifyIconW(NIM_MODIFY, &d);
    }
    if !d.hIcon.is_null() {
        DestroyIcon(d.hIcon);
    }
}

fn open() {
    unsafe {
        let w = FindWindowW(w!("Window Class"), w!("WikiHub"));
        if !w.is_null() {
            ShowWindow(w, SW_RESTORE);
            SetForegroundWindow(w);
            return;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).args(["--tab", "updates"]).spawn();
    }
}

unsafe fn menu(w: HWND) {
    let m = CreatePopupMenu();
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    AppendMenuW(m, MF_STRING, OPEN, wide(t("WikiHub öffnen", "Open WikiHub")).as_ptr());
    AppendMenuW(m, MF_STRING, END, wide(t("Bis zum nächsten Start beenden", "Quit until the next start")).as_ptr());
    let mut p = std::mem::zeroed();
    GetCursorPos(&mut p);
    // Without this the menu stays open when one clicks beside it.
    SetForegroundWindow(w);
    match TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, 0, w, std::ptr::null()) as usize {
        OPEN => open(),
        END => PostQuitMessage(0),
        _ => {}
    }
    DestroyMenu(m);
}

unsafe extern "system" fn handle(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        NEWS => tell(w),
        TRAY => match lp as u32 {
            WM_LBUTTONUP | NIN_BALLOONUSERCLICK => open(),
            WM_RBUTTONUP => menu(w),
            _ => {}
        },
        WM_CLOSE => {
            DestroyWindow(w);
        }
        // Also when a setup asks Windows to close what is in its way.
        WM_ENDSESSION if wp != 0 => PostQuitMessage(0),
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(w, m, wp, lp),
    }
    0
}
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_what_is_newer_and_installed() {
        let tool = |n: &str, v: &str| Tool { name: n.into(), version: v.into(), ..Tool::default() };
        let here = |n: &str, v: &str| Installed { name: n.into(), version: v.into(), dir: "C:\\x".into(), exe: None, remove: String::new() };
        let tools = [tool("YT-MPx-Loader", "2.3.1"), tool("GitCraft", "0.6.3"), tool("HexCraft", "1.2.0")];
        assert_eq!(updates(&tools, &[here("YT MPx Loader", "2.3.0"), here("GitCraft", "0.6.3")]), ["YT-MPx-Loader 2.3.1"]);
    }

    #[test]
    fn long_texts_are_cut() {
        let mut b = [1u16; 4];
        put(&mut b, "abcdef");
        assert_eq!(b, [97, 98, 99, 0]);
    }
}
