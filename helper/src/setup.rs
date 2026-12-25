use crate::steam::{wide, Session, Steam, PROGRAM, WEBHELPER};
use std::{
    env,
    ffi::c_void,
    fs, io,
    path::{Path, PathBuf},
    ptr,
};

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);
const COM: [u8; 8] = [0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const SHELL_LINK: Guid = Guid(0x21401, 0, 0, COM);
const I_SHELL_LINK: Guid = Guid(0x214f9, 0, 0, COM);
const I_PERSIST_FILE: Guid = Guid(0x10b, 0, 0, COM);
const CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *const c_void, model: u32) -> i32;
    fn CoCreateInstance(
        class: *const Guid,
        outer: *const c_void,
        context: u32,
        interface: *const Guid,
        out: *mut *mut c_void,
    ) -> i32;
}
#[link(name = "advapi32")]
extern "system" {
    fn RegSetKeyValueW(
        key: isize,
        path: *const u16,
        name: *const u16,
        kind: u32,
        data: *const c_void,
        len: u32,
    ) -> u32;
    fn RegDeleteTreeW(key: isize, path: *const u16) -> u32;
    fn RegGetValueW(
        key: isize,
        path: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        len: *mut u32,
    ) -> u32;
}
#[link(name = "shell32")]
extern "system" {
    fn SHGetFolderPathW(
        h: *mut c_void,
        folder: i32,
        token: *mut c_void,
        flags: u32,
        path: *mut u16,
    ) -> i32;
}

pub struct Places {
    pub shortcuts: Vec<PathBuf>,
    pub registry_key: String,
}

impl Places {
    pub fn standard() -> Places {
        let shortcuts = [0x2, 0x10].into_iter().filter_map(|folder| {
            let mut b = [0u16; 260];
            let ok = unsafe {
                SHGetFolderPathW(ptr::null_mut(), folder, ptr::null_mut(), 0, b.as_mut_ptr())
            } == 0;
            let len = b.iter().position(|c| *c == 0)?;
            ok.then(|| {
                PathBuf::from(String::from_utf16_lossy(&b[..len])).join("SteamRustHelper.lnk")
            })
        });
        Places {
            shortcuts: shortcuts.collect(),
            registry_key: r"Software\Microsoft\Windows\CurrentVersion\Uninstall\SteamRustHelper"
                .into(),
        }
    }
}

fn check(code: u32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

fn set_registry(key: &str, name: &str, value: &str) -> io::Result<()> {
    let v = wide(value);
    check(unsafe {
        RegSetKeyValueW(
            CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            1,
            v.as_ptr().cast(),
            v.len() as u32 * 2,
        )
    })
}

pub fn get_registry(key: &str, name: &str) -> Option<String> {
    let mut b = [0u16; 1024];
    let mut len = size_of_val(&b) as u32;
    let r = unsafe {
        RegGetValueW(
            CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            2,
            ptr::null_mut(),
            b.as_mut_ptr().cast(),
            &mut len,
        )
    };
    (r == 0).then(|| String::from_utf16_lossy(&b[..(len as usize / 2).saturating_sub(1)]))
}

macro_rules! com {
    ($object:expr, $index:expr, ($($t:ty),*), $($arg:expr),*) => {{
        let table = *($object as *const *const usize);
        let f: unsafe extern "system" fn(*mut c_void $(, $t)*) -> i32 = std::mem::transmute(*table.add($index));
        f($object $(, $arg)*)
    }};
}

fn shortcut(at: &Path, target: &Path) -> io::Result<()> {
    let text = |p: &Path| wide(&p.to_string_lossy());
    let ok = |code: i32| {
        if code < 0 {
            Err(io::Error::from_raw_os_error(code))
        } else {
            Ok(())
        }
    };
    unsafe {
        CoInitializeEx(ptr::null(), 2);
        let (mut link, mut file) = (ptr::null_mut::<c_void>(), ptr::null_mut::<c_void>());
        ok(CoCreateInstance(
            &SHELL_LINK,
            ptr::null(),
            1,
            &I_SHELL_LINK,
            &mut link,
        ))?;
        let result = (|| {
            ok(com!(link, 20, (*const u16), text(target).as_ptr()))?;
            ok(com!(
                link,
                9,
                (*const u16),
                text(target.parent().unwrap_or(target)).as_ptr()
            ))?;
            ok(com!(
                link,
                7,
                (*const u16),
                wide("Start or close Steam with a minimal games list").as_ptr()
            ))?;
            ok(com!(
                link,
                0,
                (*const Guid, *mut *mut c_void),
                &I_PERSIST_FILE,
                &mut file
            ))?;
            let saved = ok(com!(file, 6, (*const u16, i32), text(at).as_ptr(), 1));
            com!(file, 2, (),);
            saved
        })();
        com!(link, 2, (),);
        result
    }
}

fn expand(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some((before, name, after)) = rest
        .split_once('%')
        .and_then(|(b, r)| r.split_once('%').map(|(n, a)| (b, n, a)))
    {
        out.push_str(before);
        out.push_str(&env::var(name).unwrap_or_else(|_| format!("%{name}%")));
        rest = after;
    }
    out + rest
}

pub fn find(typed: &str) -> Result<Steam, String> {
    let path = PathBuf::from(expand(typed.trim().trim_matches('"')));
    let named = path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(WEBHELPER));
    let dir = if named {
        path.parent().unwrap_or(&path)
    } else {
        &path
    };
    Steam::at(dir).ok_or_else(|| format!("Steam was not found there.\n\n{}\n\nChoose the steamwebhelper.exe inside Steam's bin\\cef\\cef.win64 folder", path.display()))
}

pub fn suggestion() -> String {
    let usual = r"%programfiles% (x86)\Steam\bin\cef\cef.win64\steamwebhelper.exe";
    if find(usual).is_ok() {
        return usual.into();
    }
    let elsewhere = get_registry(r"Software\Valve\Steam", "SteamPath")
        .map(|p| format!(r"{}\bin\cef\cef.win64\{WEBHELPER}", p.replace('/', "\\")));
    elsewhere
        .filter(|p| find(p).is_ok())
        .unwrap_or_else(|| usual.into())
}

fn must_be_idle(steam: &Steam) -> Result<(), String> {
    if Session::active(steam) || (steam.swapped() && steam.running()) {
        return Err(
            "Steam is running with SteamRustHelper. Exit Steam, wait a few seconds and try again"
                .into(),
        );
    }
    Ok(())
}

pub fn install(steam: &Steam, from: &Path, places: &Places) -> Result<(), String> {
    must_be_idle(steam)?;
    let fail = |what: &str, e: io::Error| format!("{what}: {e}");
    if steam.swapped() {
        steam
            .restore()
            .map_err(|e| fail("Steam's own webhelper could not be put back", e))?;
    }
    let program = steam.program();
    fs::copy(from, &program)
        .map_err(|e| fail(&format!("{} could not be written", program.display()), e))?;
    for s in &places.shortcuts {
        shortcut(s, &program).map_err(|e| {
            fail(
                &format!("The shortcut {} could not be made", s.display()),
                e,
            )
        })?;
    }
    let path = program.display();
    for (name, value) in [
        ("DisplayName", "SteamRustHelper".to_owned()),
        ("DisplayVersion", env!("CARGO_PKG_VERSION").to_owned()),
        ("DisplayIcon", path.to_string()),
        (
            "InstallLocation",
            program.parent().unwrap_or(&program).display().to_string(),
        ),
        ("UninstallString", format!("\"{path}\" /uninstall")),
    ] {
        set_registry(&places.registry_key, name, &value)
            .map_err(|e| fail("The entry in Windows' app list could not be made", e))?;
    }
    Ok(())
}

pub fn uninstall(steam: &Steam, places: &Places) -> Result<(), String> {
    must_be_idle(steam)?;
    if steam.swapped() {
        steam
            .restore()
            .map_err(|e| format!("Steam's own webhelper could not be put back: {e}"))?;
    }
    for s in &places.shortcuts {
        let _ = fs::remove_file(s);
    }
    unsafe { RegDeleteTreeW(CURRENT_USER, wide(&places.registry_key).as_ptr()) };
    Ok(())
}

pub fn removal_copy() -> io::Result<PathBuf> {
    let copy = env::temp_dir().join(format!("remove-{PROGRAM}"));
    fs::copy(env::current_exe()?, &copy)?;
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_the_suggested_path() {
        let program_files = env::var("programfiles").unwrap();
        assert_eq!(
            expand(r"%programfiles% (x86)\Steam"),
            format!(r"{program_files} (x86)\Steam")
        );
        assert_eq!(expand("100% %no_such_name% x"), "100% %no_such_name% x");
        assert_eq!(expand("plain"), "plain");
    }
}
