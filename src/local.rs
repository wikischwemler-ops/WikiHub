//! What is on this computer: the list of installed programs that Windows keeps, and the work on
//! it, which is done by the setups themselves.
use crate::catalog::{Setup, Source};
use sha2::Digest;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub name: String,
    pub version: String,
    pub dir: PathBuf,
    /// The program itself, when it was found.
    pub exe: Option<PathBuf>,
    pub remove: String,
}

/// Every installed program with a folder of its own.
pub fn all() -> Vec<Installed> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    let mut out: Vec<Installed> = Vec::new();
    for (root, flags) in [(HKEY_CURRENT_USER, 0), (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY), (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY)] {
        let Ok(list) = winreg::RegKey::predef(root).open_subkey_with_flags("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall", KEY_READ | flags) else { continue };
        for key in list.enum_keys().flatten().filter_map(|k| list.open_subkey_with_flags(k, KEY_READ | flags).ok()) {
            let get = |n: &str| key.get_value::<String, _>(n).unwrap_or_default();
            let (name, dir) = (get("DisplayName"), PathBuf::from(get("InstallLocation").trim_matches('"')));
            if name.is_empty() || dir.as_os_str().is_empty() || out.iter().any(|i| i.name == name) {
                continue;
            }
            out.push(Installed { exe: program(&dir, &name), version: get("DisplayVersion"), remove: get("UninstallString"), name, dir });
        }
    }
    out
}

/// The entry of a program in the list.
pub fn find<'a>(list: &'a [Installed], name: &str) -> Option<&'a Installed> {
    list.iter().find(|i| i.name.eq_ignore_ascii_case(name))
}

fn program(dir: &Path, name: &str) -> Option<PathBuf> {
    let p = dir.join(format!("{name}.exe"));
    p.is_file().then_some(p)
}

/// Loads a setup and checks it against the checksum of GitHub. `done` counts the bytes.
pub fn download(source: &Source, setup: &Setup, done: &AtomicU64, stop: &dyn Fn() -> bool) -> Result<PathBuf, Problem> {
    if setup.sha256.len() != 64 {
        return Err(Problem::NoChecksum);
    }
    let io = |e: std::io::Error| Problem::Other(e.to_string());
    let dir = std::env::temp_dir().join("WikiHub");
    std::fs::create_dir_all(&dir).map_err(io)?;
    let dest = dir.join(&setup.file);
    let mut from = source.open(setup).map_err(Problem::Net)?;
    let mut file = std::fs::File::create(&dest).map_err(io)?;
    let mut hash = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    done.store(0, Ordering::Relaxed);
    let result = loop {
        if stop() {
            break Err(Problem::Stopped);
        }
        match from.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                hash.update(&buf[..n]);
                if let Err(e) = file.write_all(&buf[..n]) {
                    break Err(io(e));
                }
                done.fetch_add(n as u64, Ordering::Relaxed);
            }
            Err(_) => break Err(Problem::Net(crate::catalog::Error::Offline)),
        }
    };
    drop(file);
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let result = result.and(if got == setup.sha256 { Ok(()) } else { Err(Problem::Damaged) });
    if result.is_err() {
        let _ = std::fs::remove_file(&dest);
    }
    result.map(|()| dest)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// The program is open and does not close.
    Open,
    Net(crate::catalog::Error),
    NoChecksum,
    Damaged,
    Stopped,
    /// The setup ended with this code.
    Setup(i32),
    /// It ended well, but Windows does not list the new version.
    NotThere,
    Other(String),
}

/// Runs a checked setup without its window and waits for it.
pub fn install(setup: &Path, name: &str, version: &str) -> Result<(), Problem> {
    let code = Command::new(setup)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS"])
        .status()
        .map_err(|e| Problem::Other(e.to_string()))?;
    let _ = std::fs::remove_file(setup);
    match code.code() {
        Some(0) => {}
        c => return Err(Problem::Setup(c.unwrap_or(-1))),
    }
    let there = find(&all(), name).is_some_and(|i| !crate::catalog::newer(version, &i.version));
    if there { Ok(()) } else { Err(Problem::NotThere) }
}

/// Starts a checked setup for WikiHub itself; it closes this window and opens the new one.
pub fn install_self(setup: &Path) -> Result<(), Problem> {
    Command::new(setup)
        .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS"])
        .spawn()
        .map(|_| ())
        .map_err(|e| Problem::Other(e.to_string()))
}

/// Runs the removal of a program. It goes on in a copy of itself, so the list tells the end.
pub fn remove(i: &Installed) -> Result<(), Problem> {
    let exe = i.remove.trim().trim_matches('"');
    let code = Command::new(exe)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .status()
        .map_err(|e| Problem::Other(e.to_string()))?;
    if code.code() != Some(0) {
        return Err(Problem::Setup(code.code().unwrap_or(-1)));
    }
    let end = Instant::now() + Duration::from_secs(60);
    while find(&all(), &i.name).is_some() {
        if Instant::now() > end {
            return Err(Problem::Other("timeout".into()));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

/// Starts a program in its folder.
pub fn start(i: &Installed) -> Result<(), String> {
    let exe = i.exe.as_ref().ok_or("?")?;
    Command::new(exe).current_dir(&i.dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Shows a folder or a web page with the program that Windows uses for it.
pub fn show(what: &str) {
    // Only pages of GitHub and folders on this computer.
    if what.starts_with("https://github.com/") || Path::new(what).is_dir() {
        let _ = Command::new("explorer.exe").arg(what).spawn();
    }
}

/// Process ids and names of the running programs, names lowercase.
fn processes() -> Vec<(u32, String)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut e);
        while more != 0 {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            out.push((e.th32ProcessID, String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase()));
            more = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

/// Names of the running programs, lowercase.
pub fn running() -> Vec<String> {
    processes().into_iter().map(|p| p.1).collect()
}

pub fn is_running(list: &[String], name: &str) -> bool {
    list.contains(&format!("{}.exe", name.to_lowercase()))
}

/// The windows of a program that can be seen.
fn windows(name: &str) -> Vec<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};
    struct Search(Vec<u32>, Vec<HWND>);
    unsafe extern "system" fn each(w: HWND, p: LPARAM) -> BOOL {
        let s = &mut *(p as *mut Search);
        let mut id = 0;
        GetWindowThreadProcessId(w, &mut id);
        if s.0.contains(&id) && IsWindowVisible(w) != 0 {
            s.1.push(w);
        }
        1
    }
    let exe = format!("{}.exe", name.to_lowercase());
    let mut s = Search(processes().into_iter().filter(|p| p.1 == exe).map(|p| p.0).collect(), Vec::new());
    unsafe { EnumWindows(Some(each), &mut s as *mut Search as LPARAM) };
    s.1
}

/// Closes the windows of a program the way its X does, so that it can still ask about unsaved
/// work. A window that stays is an error; a program without windows is left to its setup.
pub fn close(name: &str) -> Result<(), Problem> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    for w in windows(name) {
        unsafe { PostMessageW(w, WM_CLOSE, 0, 0) };
    }
    let end = Instant::now() + Duration::from_secs(20);
    while !windows(name).is_empty() {
        if Instant::now() > end {
            return Err(Problem::Open);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Writing its settings may take a moment longer than its window.
    let end = Instant::now() + Duration::from_secs(3);
    while is_running(&running(), name) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Width and height of the icons: sharp on screens with 150 % and more.
pub const ICON: usize = 64;

/// The icon of a program as `ICON` × `ICON` RGBA points. Windows picks the picture of this size;
/// the "large" icon would have another size on each screen.
pub fn icon(exe: &Path) -> Option<Vec<u8>> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Graphics::Gdi::{DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS};
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, PrivateExtractIconsW, ICONINFO};
    const N: i32 = ICON as i32;
    let wide: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let mut icon = std::ptr::null_mut();
        if PrivateExtractIconsW(wide.as_ptr(), 0, N, N, &mut icon, std::ptr::null_mut(), 1, 0) != 1 || icon.is_null() {
            return None;
        }
        let mut info: ICONINFO = std::mem::zeroed();
        let known = GetIconInfo(icon, &mut info) != 0;
        let mut px = vec![0u8; (N * N * 4) as usize];
        let mut lines = 0;
        if known {
            let mut b: BITMAPINFO = std::mem::zeroed();
            b.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: N, biHeight: -N, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            let dc = GetDC(std::ptr::null_mut());
            lines = GetDIBits(dc, info.hbmColor, 0, N as u32, px.as_mut_ptr().cast(), &mut b, DIB_RGB_COLORS);
            ReleaseDC(std::ptr::null_mut(), dc);
            DeleteObject(info.hbmColor);
            DeleteObject(info.hbmMask);
        }
        DestroyIcon(icon);
        // An icon without transparency values would be invisible.
        if lines != N || px.chunks(4).all(|p| p[3] == 0) {
            return None;
        }
        px.chunks_mut(4).for_each(|p| p.swap(0, 2));
        Some(px)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_program_by_name_only() {
        let i = |name: &str| Installed { name: name.into(), version: "1".into(), dir: "C:\\x".into(), exe: None, remove: String::new() };
        let list = [i("GitCraft Helper"), i("gitcraft")];
        assert_eq!(find(&list, "GitCraft").unwrap().name, "gitcraft");
        assert!(find(&list, "Git").is_none());
    }

    #[test]
    fn sees_running_programs() {
        let me = std::env::current_exe().unwrap();
        let me = me.file_stem().unwrap().to_string_lossy().to_string();
        let list = running();
        assert!(is_running(&list, &me), "{me} in {list:?}");
        assert!(!is_running(&list, "no such program"));
    }

    #[test]
    fn refuses_a_setup_without_checksum() {
        let setup = Setup { file: "a.exe".into(), url: "x".into(), size: 1, sha256: String::new() };
        assert_eq!(download(&Source::github(), &setup, &AtomicU64::new(0), &|| false), Err(Problem::NoChecksum));
    }
}
