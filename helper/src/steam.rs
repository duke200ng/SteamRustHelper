use std::{
    collections::BTreeSet,
    ffi::{c_void, OsString},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io, mem,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::Command,
    ptr,
    thread::sleep,
    time::{Duration, Instant},
};

type Handle = *mut c_void;

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    name: [u16; 260],
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
    fn Process32FirstW(h: Handle, e: *mut ProcessEntry) -> i32;
    fn Process32NextW(h: Handle, e: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn QueryFullProcessImageNameW(h: Handle, flags: u32, name: *mut u16, len: *mut u32) -> i32;
    fn TerminateProcess(h: Handle, code: u32) -> i32;
    fn CloseHandle(h: Handle) -> i32;
    fn CreateMutexW(security: *const c_void, owned: i32, name: *const u16) -> Handle;
    fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> Handle;
    fn ReleaseMutex(h: Handle) -> i32;
    fn WaitForSingleObject(h: Handle, ms: u32) -> u32;
}

#[link(name = "user32")]
extern "system" {
    fn EnumWindows(f: unsafe extern "system" fn(Handle, isize) -> i32, data: isize) -> i32;
    fn GetWindowThreadProcessId(h: Handle, pid: *mut u32) -> u32;
    fn IsWindowVisible(h: Handle) -> i32;
    fn PostMessageW(h: Handle, m: u32, w: usize, l: isize) -> i32;
}

pub const WEBHELPER: &str = "steamwebhelper.exe";
pub const PROGRAM: &str = "SteamRustHelper.exe";
pub const LOG_NAME: &str = "webhelper_minimal.txt";
const LOCK_WAIT: Duration = Duration::from_secs(10);
const GAME_CLOSE_WAIT: Duration = Duration::from_secs(5);
const RESTART_WAIT: Duration = Duration::from_secs(3);

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().filter(|c| *c != 0).chain([0]).collect()
}

fn retry(mut f: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let start = Instant::now();
    loop {
        match f() {
            Err(_) if start.elapsed() < LOCK_WAIT => sleep(Duration::from_millis(100)),
            r => return r,
        }
    }
}

fn remove(p: &Path) -> io::Result<()> {
    match fs::remove_file(p) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub fn is_ours(p: &Path) -> io::Result<bool> {
    Ok(fs::read(p)?
        .windows(LOG_NAME.len())
        .any(|w| w == LOG_NAME.as_bytes()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Steam {
    root: PathBuf,
    dir: PathBuf,
}

impl Steam {
    pub fn at(dir: &Path) -> Option<Steam> {
        let root = dir.ancestors().nth(3)?;
        let s = Steam {
            root: root.into(),
            dir: dir.into(),
        };
        ((s.live().is_file() || s.original().is_file()) && s.exe().is_file()).then_some(s)
    }

    pub fn exe(&self) -> PathBuf {
        self.root.join("steam.exe")
    }

    pub fn live(&self) -> PathBuf {
        self.dir.join(WEBHELPER)
    }

    fn original(&self) -> PathBuf {
        self.dir.join("steamwebhelper.exe.original")
    }

    fn leftover(&self) -> PathBuf {
        self.dir.join("steamwebhelper.exe.old")
    }

    pub fn program(&self) -> PathBuf {
        self.dir.join(PROGRAM)
    }

    pub fn swapped(&self) -> bool {
        is_ours(&self.live()).unwrap_or(false)
    }

    pub fn restore(&self) -> io::Result<()> {
        let (live, original, old) = (self.live(), self.original(), self.leftover());
        if live.is_file() && !is_ours(&live)? {
            remove(&original)?;
        } else if original.is_file() {
            if live.is_file() {
                retry(|| remove(&old).and_then(|()| fs::rename(&live, &old)))?;
            }
            retry(|| fs::rename(&original, &live))?;
        } else {
            return Err(io::Error::other("Steam's original steamwebhelper.exe is missing. Start Steam from its normal shortcut so it can repair itself"));
        }
        let _ = remove(&old);
        Ok(())
    }

    pub fn swap(&self, program: &Path) -> io::Result<()> {
        self.restore()?;
        let new = self.dir.join("steamwebhelper.exe.new");
        fs::copy(program, &new)?;
        fs::rename(self.live(), self.original())?;
        fs::rename(&new, self.live())
            .inspect_err(|_| drop(fs::rename(self.original(), self.live())))
    }

    pub fn processes(&self) -> Vec<u32> {
        let exe = real(&self.exe());
        let steam = processes()
            .into_iter()
            .filter(|p| p.name.eq_ignore_ascii_case("steam.exe"));
        steam
            .filter(|p| image(p.pid).is_none_or(|i| real(&i) == exe))
            .map(|p| p.pid)
            .collect()
    }

    fn libraries(&self) -> Vec<PathBuf> {
        let list =
            fs::read_to_string(self.root.join(r"steamapps\libraryfolders.vdf")).unwrap_or_default();
        let others = list.lines().filter_map(|l| {
            l.trim()
                .strip_prefix("\"path\"")?
                .split('"')
                .nth(1)
                .map(|p| PathBuf::from(p.replace(r"\\", r"\")))
        });
        others
            .chain([self.root.clone()])
            .filter_map(|l| fs::canonicalize(l.join(r"steamapps\common")).ok())
            .collect()
    }

    fn games(&self) -> Vec<(u32, String)> {
        let libraries = self.libraries();
        let game = |pid| {
            let path = real(&image(pid)?);
            let inside = libraries.iter().find_map(|l| path.strip_prefix(l).ok())?;
            Some((
                pid,
                inside
                    .components()
                    .next()?
                    .as_os_str()
                    .to_string_lossy()
                    .into_owned(),
            ))
        };
        processes()
            .into_iter()
            .filter_map(|p| game(p.pid))
            .collect()
    }

    pub fn game_names(&self) -> Vec<String> {
        self.games()
            .into_iter()
            .map(|g| g.1)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn stop_games(&self) -> io::Result<()> {
        let pids: Vec<u32> = self.games().iter().map(|g| g.0).collect();
        unsafe { EnumWindows(close_window, &raw const pids as isize) };
        let start = Instant::now();
        loop {
            let games = self.games();
            if games.is_empty() {
                return Ok(());
            }
            if start.elapsed() > GAME_CLOSE_WAIT {
                games.iter().for_each(|g| drop(end(g.0)));
            }
            if start.elapsed() > GAME_CLOSE_WAIT * 2 {
                return Err(io::Error::other(format!(
                    "{} could not be stopped, so Steam stays open",
                    self.game_names().join(", ")
                )));
            }
            sleep(Duration::from_millis(200));
        }
    }

    pub fn running(&self) -> bool {
        !self.processes().is_empty()
    }

    pub fn wait_closed(&self, limit: Duration) -> bool {
        let start = Instant::now();
        while self.running() {
            if start.elapsed() > limit {
                return false;
            }
            sleep(Duration::from_millis(200));
        }
        true
    }

    pub fn ask_to_close(&self) -> io::Result<()> {
        Command::new(self.exe())
            .arg("-shutdown")
            .current_dir(&self.root)
            .spawn()
            .map(drop)
    }

    pub fn kill(&self) -> io::Result<()> {
        self.processes().into_iter().try_for_each(end)
    }

    pub fn session(&self, program: &Path) -> io::Result<()> {
        let _session = Session::begin(self)?;
        let result = self.swap(program).and_then(|()| {
            let mut steam = Command::new(self.exe())
                .arg("-noverifyfiles")
                .current_dir(&self.root)
                .spawn()?;
            steam.wait()?;
            let mut ended = Instant::now();
            while ended.elapsed() < RESTART_WAIT {
                if self.running() {
                    self.wait_closed(Duration::MAX);
                    ended = Instant::now();
                }
                sleep(Duration::from_millis(200));
            }
            Ok(())
        });
        result.and(self.restore())
    }
}

struct Process {
    pid: u32,
    name: String,
}

fn processes() -> Vec<Process> {
    let mut found = Vec::new();
    unsafe {
        let list = CreateToolhelp32Snapshot(2, 0);
        let mut e: ProcessEntry = mem::zeroed();
        e.size = size_of::<ProcessEntry>() as u32;
        let mut more = Process32FirstW(list, &mut e);
        while more != 0 {
            let len = e.name.iter().position(|c| *c == 0).unwrap_or(0);
            found.push(Process {
                pid: e.pid,
                name: String::from_utf16_lossy(&e.name[..len]),
            });
            more = Process32NextW(list, &mut e);
        }
        CloseHandle(list);
    }
    found
}

fn end(pid: u32) -> io::Result<()> {
    unsafe {
        let h = OpenProcess(1, 0, pid);
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        let result = if TerminateProcess(h, 1) != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        };
        CloseHandle(h);
        result
    }
}

unsafe extern "system" fn close_window(h: Handle, pids: isize) -> i32 {
    const WM_CLOSE: u32 = 0x10;
    let mut owner = 0;
    GetWindowThreadProcessId(h, &mut owner);
    if IsWindowVisible(h) != 0 && (*(pids as *const Vec<u32>)).contains(&owner) {
        PostMessageW(h, WM_CLOSE, 0, 0);
    }
    1
}

fn real(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.into())
}

fn image(pid: u32) -> Option<PathBuf> {
    let mut b = [0u16; 1024];
    let mut len = b.len() as u32;
    unsafe {
        let h = OpenProcess(0x1000, 0, pid);
        if h.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(h, 0, b.as_mut_ptr(), &mut len);
        CloseHandle(h);
        (ok != 0).then(|| OsString::from_wide(&b[..len as usize]).into())
    }
}

pub struct Session(Handle);

impl Session {
    fn name(steam: &Steam) -> Vec<u16> {
        let mut h = DefaultHasher::new();
        steam.dir.to_string_lossy().to_lowercase().hash(&mut h);
        wide(&format!("Local\\SteamRustHelper_{:016x}", h.finish()))
    }

    fn begin(steam: &Steam) -> io::Result<Session> {
        unsafe {
            let h = CreateMutexW(ptr::null(), 0, Session::name(steam).as_ptr());
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            if !matches!(WaitForSingleObject(h, 30_000), 0 | 0x80) {
                CloseHandle(h);
                return Err(io::Error::other(
                    "Another SteamRustHelper session is still ending. Try again in a moment",
                ));
            }
            Ok(Session(h))
        }
    }

    pub fn active(steam: &Steam) -> bool {
        unsafe {
            let h = OpenMutexW(0x10_0000, 0, Session::name(steam).as_ptr());
            !h.is_null() && CloseHandle(h) != 0
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

pub fn hand_back(program: &Path) -> io::Result<Option<i32>> {
    let Some(steam) = program.parent().and_then(Steam::at) else {
        return Ok(None);
    };
    if Session::active(&steam)
        || program.file_name() != steam.live().file_name()
        || !steam.original().is_file()
    {
        return Ok(None);
    }
    steam.restore()?;
    let status = Command::new(steam.live())
        .args(std::env::args_os().skip(1))
        .status()?;
    Ok(Some(status.code().unwrap_or(1)))
}
