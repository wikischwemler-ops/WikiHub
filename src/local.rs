//! What is on this computer: the list of installed programs that Windows keeps, and the work on
//! it, which is done by the setups themselves.
use crate::catalog::{Setup, Source};
use crate::version;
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

/// Every installed program with a folder of its own, each once. Its version is what the program
/// says itself when it can be asked, else what its setup told Windows.
pub fn all() -> Vec<Installed> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    let mut out: Vec<Installed> = Vec::new();
    for (root, flags) in [(HKEY_CURRENT_USER, 0), (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY), (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY)] {
        let Ok(list) = winreg::RegKey::predef(root).open_subkey_with_flags("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall", KEY_READ | flags) else { continue };
        for key in list.enum_keys().flatten().filter_map(|k| list.open_subkey_with_flags(k, KEY_READ | flags).ok()) {
            let get = |n: &str| key.get_value::<String, _>(n).unwrap_or_default();
            let (name, dir) = (get("DisplayName"), PathBuf::from(get("InstallLocation").trim_matches('"')));
            if name.is_empty() || dir.as_os_str().is_empty() {
                continue;
            }
            let exe = program(&dir, &name, &get("DisplayIcon"));
            let version = exe.as_deref().and_then(version::ask).unwrap_or_else(|| get("DisplayVersion"));
            out.push(Installed { exe, version, remove: get("UninstallString"), name, dir });
        }
    }
    once(out)
}

/// An old setup can leave a second entry for the same program. The one whose program is there
/// counts, then the newer one.
fn once(all: Vec<Installed>) -> Vec<Installed> {
    let mut out: Vec<Installed> = Vec::new();
    for i in all {
        match out.iter_mut().find(|o| version::key(&o.name) == version::key(&i.name)) {
            Some(o) => {
                let (new, old) = (i.exe.is_some(), o.exe.is_some());
                if (new && !old) || (new == old && crate::catalog::newer(&i.version, &o.version)) {
                    *o = i;
                }
            }
            None => out.push(i),
        }
    }
    out
}

/// The entry of a program in the list.
pub fn find<'a>(list: &'a [Installed], name: &str) -> Option<&'a Installed> {
    let key = version::key(name);
    list.iter().find(|i| version::key(&i.name) == key)
}

/// The program in its folder: named like it, or the one whose icon Windows shows.
fn program(dir: &Path, name: &str, icon: &str) -> Option<PathBuf> {
    let plain = dir.join(format!("{name}.exe"));
    if plain.is_file() {
        return Some(plain);
    }
    let key = version::key(name);
    let is_exe = |p: &PathBuf| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    let named = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| is_exe(p) && p.file_stem().is_some_and(|s| version::key(&s.to_string_lossy()) == key));
    named.or_else(|| {
        let icon = PathBuf::from(icon.rsplit_once(',').map_or(icon, |(p, n)| if n.trim().parse::<i32>().is_ok() { p } else { icon }).trim_matches('"'));
        (is_exe(&icon) && icon.parent() == Some(dir) && icon.is_file() && !icon.file_name()?.to_string_lossy().to_lowercase().starts_with("unins")).then_some(icon)
    })
}

/// File name of a program while it runs, lowercase.
pub fn file_of(list: &[Installed], name: &str) -> String {
    let exe = find(list, name).and_then(|i| i.exe.as_ref()?.file_name().map(|f| f.to_string_lossy().to_lowercase()));
    exe.unwrap_or_else(|| format!("{}.exe", name.to_lowercase()))
}

/// Runs a setup and waits for it. One that needs the rights of an administrator is started again
/// with the question of Windows for them.
fn run(exe: &Path, args: &[&str]) -> Result<i32, Problem> {
    const ELEVATION_REQUIRED: i32 = 740;
    match Command::new(exe).args(args).status() {
        Ok(s) => Ok(s.code().unwrap_or(-1)),
        Err(e) if e.raw_os_error() == Some(ELEVATION_REQUIRED) => elevated(exe, &args.join(" ")),
        Err(e) => Err(Problem::Other(e.to_string())),
    }
}

fn elevated(exe: &Path, args: &str) -> Result<i32, Problem> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    let file: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let args: Vec<u16> = args.encode_utf16().chain([0]).collect();
    unsafe {
        let mut i: SHELLEXECUTEINFOW = std::mem::zeroed();
        i.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        i.fMask = SEE_MASK_NOCLOSEPROCESS;
        i.lpVerb = windows_sys::core::w!("runas");
        (i.lpFile, i.lpParameters, i.nShow) = (file.as_ptr(), args.as_ptr(), 1);
        // The user can say no.
        if ShellExecuteExW(&mut i) == 0 || i.hProcess.is_null() {
            return Err(Problem::Stopped);
        }
        let mut code = 0;
        WaitForSingleObject(i.hProcess, INFINITE);
        GetExitCodeProcess(i.hProcess, &mut code);
        CloseHandle(i.hProcess);
        Ok(code as i32)
    }
}

/// Loads a setup and checks it against the checksum of GitHub. `done` counts the bytes.
/// When the connection breaks, it goes on where it stopped.
pub fn download(source: &Source, setup: &Setup, done: &AtomicU64, stop: &dyn Fn() -> bool) -> Result<PathBuf, Problem> {
    if setup.sha256.len() != 64 {
        return Err(Problem::NoChecksum);
    }
    let io = |e: std::io::Error| Problem::Other(e.to_string());
    let dir = std::env::temp_dir().join("WikiHub");
    std::fs::create_dir_all(&dir).map_err(io)?;
    let dest = dir.join(&setup.file);
    let mut file = std::fs::File::create(&dest).map_err(io)?;
    let result = load(source, setup, &mut file, done, stop);
    drop(file);
    if result.is_err() {
        let _ = std::fs::remove_file(&dest);
    }
    result.map(|()| dest)
}

fn load(source: &Source, setup: &Setup, file: &mut std::fs::File, done: &AtomicU64, stop: &dyn Fn() -> bool) -> Result<(), Problem> {
    use crate::catalog::Error;
    /// Pauses in seconds between tries that bring nothing new.
    const PAUSES: [u64; 5] = [1, 2, 4, 8, 15];
    let io = |e: std::io::Error| Problem::Other(e.to_string());
    let (mut hash, mut have, mut vain) = (sha2::Sha256::new(), 0u64, 0);
    let mut buf = vec![0u8; 1 << 16];
    done.store(0, Ordering::Relaxed);
    loop {
        let before = have;
        match source.open(setup, have) {
            Ok((mut from, at)) => {
                if at != have {
                    // The server begins again.
                    std::io::Seek::rewind(file).and_then(|()| file.set_len(0)).map_err(io)?;
                    (hash, have) = (sha2::Sha256::new(), 0);
                }
                loop {
                    if stop() {
                        return Err(Problem::Stopped);
                    }
                    let Ok(n) = from.read(&mut buf) else { break };
                    if n == 0 {
                        break;
                    }
                    hash.update(&buf[..n]);
                    file.write_all(&buf[..n]).map_err(io)?;
                    have += n as u64;
                    done.store(have, Ordering::Relaxed);
                }
                if have >= setup.size {
                    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
                    return if got == setup.sha256 { Ok(()) } else { Err(Problem::Damaged) };
                }
            }
            Err(Error::Offline) | Err(Error::Other(_)) => {}
            Err(e) => return Err(Problem::Net(e)),
        }
        vain = if have > before { 0 } else { vain + 1 };
        let Some(pause) = PAUSES.get(vain) else { return Err(Problem::Broken) };
        let end = Instant::now() + Duration::from_secs(*pause);
        while Instant::now() < end {
            if stop() {
                return Err(Problem::Stopped);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// The program is open and does not close.
    Open,
    Net(crate::catalog::Error),
    NoChecksum,
    Damaged,
    /// The connection broke again and again.
    Broken,
    Stopped,
    /// The setup ended with this code.
    Setup(i32),
    /// It ended well, but Windows does not list the new version.
    NotThere,
    Other(String),
}

/// Runs a checked setup without its window and waits for it.
pub fn install(setup: &Path, name: &str, version: &str) -> Result<(), Problem> {
    let code = run(setup, &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS"]);
    let _ = std::fs::remove_file(setup);
    match code? {
        0 => {}
        c => return Err(Problem::Setup(c)),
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
    let code = run(Path::new(exe), &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])?;
    if code != 0 {
        return Err(Problem::Setup(code));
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

/// `file` comes from `file_of`.
pub fn is_running(list: &[String], file: &str) -> bool {
    list.iter().any(|f| f == file)
}

/// The windows of a program that can be seen.
fn windows(file: &str) -> Vec<windows_sys::Win32::Foundation::HWND> {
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
    let mut s = Search(processes().into_iter().filter(|p| p.1 == file).map(|p| p.0).collect(), Vec::new());
    unsafe { EnumWindows(Some(each), &mut s as *mut Search as LPARAM) };
    s.1
}

/// Closes the windows of a program the way its X does, so that it can still ask about unsaved
/// work. A window that stays is an error; a program without windows is left to its setup.
pub fn close(file: &str) -> Result<(), Problem> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    for w in windows(file) {
        unsafe { PostMessageW(w, WM_CLOSE, 0, 0) };
    }
    let end = Instant::now() + Duration::from_secs(20);
    while !windows(file).is_empty() {
        if Instant::now() > end {
            return Err(Problem::Open);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Writing its settings may take a moment longer than its window.
    let end = Instant::now() + Duration::from_secs(3);
    while is_running(&running(), file) && Instant::now() < end {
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
    fn an_old_entry_does_not_hide_the_program() {
        let i = |name: &str, version: &str, exe: Option<&str>| Installed { name: name.into(), version: version.into(), dir: "C:\\x".into(), exe: exe.map(Into::into), remove: String::new() };
        let gone = i("PhoMiniPrint 1.2.0", "1.2.0", None);
        let here = i("PhoMiniPrint 1.1.1", "1.1.1", Some("C:\\x\\PhoMiniPrint.exe"));
        for l in [vec![gone.clone(), here.clone()], vec![here.clone(), gone]] {
            let l = once(l);
            assert_eq!((l.len(), find(&l, "PhoMiniPrint")), (1, Some(&here)));
        }
        assert_eq!(once(vec![i("A", "1.0", None), i("A", "1.1", None)])[0].version, "1.1");
    }

    #[test]
    fn finds_the_program_file() {
        let d = std::env::temp_dir().join(format!("wikihub-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for f in ["unins000.exe", "YtMp3Loader.exe", "Esp32LogicAnalyzer.exe"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        let icon = |f: &str| format!("{},0", d.join(f).display());
        assert_eq!(program(&d, "Esp32 LogicAnalyzer", ""), Some(d.join("Esp32LogicAnalyzer.exe")));
        assert_eq!(program(&d, "YT MPx Loader", &icon("YtMp3Loader.exe")), Some(d.join("YtMp3Loader.exe")));
        assert_eq!(program(&d, "Other", &icon("unins000.exe")), None);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A server that hangs up after 1000 bytes each time, and may not know how to go on.
    fn shaky(data: Vec<u8>, goes_on: bool) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut part = 1000;
            for mut c in l.incoming().flatten() {
                let mut ask = [0u8; 2000];
                let n = c.read(&mut ask).unwrap_or(0);
                let ask = String::from_utf8_lossy(&ask[..n]).to_lowercase();
                let from = ask.split("range: bytes=").nth(1).and_then(|r| r.split('-').next()?.parse::<usize>().ok()).filter(|_| goes_on).unwrap_or(0);
                let rest = &data[from..];
                let _ = write!(c, "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", if from > 0 { "206 Partial" } else { "200 OK" }, rest.len());
                let _ = c.write_all(&rest[..rest.len().min(part)]);
                if !goes_on {
                    part += 2000;
                }
            }
        });
        base
    }

    #[test]
    fn a_broken_download_goes_on() {
        let data: Vec<u8> = (0..3500u32).map(|i| (i % 251) as u8).collect();
        let sha256: String = sha2::Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
        for goes_on in [true, false] {
            let base = shaky(data.clone(), goes_on);
            let setup = Setup { file: format!("shaky-{goes_on}.exe"), url: format!("{base}/x"), size: 3500, sha256: sha256.clone() };
            let done = AtomicU64::new(0);
            let p = download(&Source::local(base), &setup, &done, &|| false).unwrap();
            assert_eq!((std::fs::read(&p).unwrap() == data, done.load(Ordering::Relaxed)), (true, 3500));
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn a_wrong_download_is_thrown_away() {
        let base = shaky(vec![7; 500], true);
        let setup = Setup { file: "wrong.exe".into(), url: format!("{base}/x"), size: 500, sha256: "0".repeat(64) };
        assert_eq!(download(&Source::local(base), &setup, &AtomicU64::new(0), &|| false), Err(Problem::Damaged));
        assert!(!std::env::temp_dir().join("WikiHub").join("wrong.exe").exists());
    }

    #[test]
    fn sees_running_programs() {
        let me = std::env::current_exe().unwrap();
        let me = me.file_name().unwrap().to_string_lossy().to_lowercase();
        let list = running();
        assert!(is_running(&list, &me), "{me} in {list:?}");
        assert!(!is_running(&list, "no such program.exe"));
    }

    #[test]
    fn refuses_a_setup_without_checksum() {
        let setup = Setup { file: "a.exe".into(), url: "x".into(), size: 1, sha256: String::new() };
        assert_eq!(download(&Source::github(), &setup, &AtomicU64::new(0), &|| false), Err(Problem::NoChecksum));
    }
}
