use minimal_webhelper::{
    setup::{self, get_registry, Places},
    steam::{is_ours, Steam},
};
use std::{
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    ptr,
    thread::sleep,
    time::{Duration, Instant, SystemTime},
};

type Hwnd = *mut c_void;
#[link(name = "user32")]
extern "system" {
    fn FindWindowExW(parent: Hwnd, after: Hwnd, class: *const u16, title: *const u16) -> Hwnd;
    fn GetWindowThreadProcessId(h: Hwnd, pid: *mut u32) -> u32;
    fn PostMessageW(h: Hwnd, m: u32, w: usize, l: isize) -> i32;
}

const OURS: &str = env!("CARGO_BIN_EXE_SteamRustHelper");
const FAKE: &str = env!("CARGO_BIN_EXE_fake-steam");
const RESTART: usize = 1000;
const LAUNCH: usize = 1001;
const EXIT: usize = 1002;

fn until(what: &str, limit: u64, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(limit),
            "timed out waiting for {what}"
        );
        sleep(Duration::from_millis(20));
    }
}

fn dialog_of(pid: u32) -> Option<Hwnd> {
    let class: Vec<u16> = "#32770\0".encode_utf16().collect();
    let mut h = ptr::null_mut();
    loop {
        h = unsafe { FindWindowExW(ptr::null_mut(), h, class.as_ptr(), ptr::null()) };
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(h, &mut owner) };
        if h.is_null() || owner == pid {
            return (!h.is_null()).then_some(h);
        }
    }
}

struct Launcher(Child);

impl Drop for Launcher {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

impl Launcher {
    fn ended(&mut self) -> bool {
        self.0.try_wait().unwrap().is_some()
    }
}

struct Folder {
    root: PathBuf,
    steam: Steam,
    written: SystemTime,
}

impl Folder {
    fn new(name: &str) -> Folder {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("Fake Steam {name}"));
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        let dir = root.join(r"bin\cef\cef.win64");
        fs::create_dir_all(&dir).unwrap();
        fs::copy(FAKE, root.join("steam.exe")).unwrap();
        fs::copy(FAKE, dir.join("steamwebhelper.exe")).unwrap();
        let steam = Steam::at(&dir).unwrap();
        let written = fs::metadata(steam.live()).unwrap().modified().unwrap();
        fs::copy(OURS, steam.program()).unwrap();
        Folder {
            root,
            steam,
            written,
        }
    }

    fn alias(&self) -> Steam {
        Steam::at(Path::new(
            &self
                .steam
                .live()
                .parent()
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/"),
        ))
        .unwrap()
    }

    fn log(&self) -> String {
        fs::read_to_string(self.root.join("fake.log")).unwrap_or_default()
    }

    fn menu(&self, button: usize) -> Launcher {
        let c = Launcher(Command::new(self.steam.program()).spawn().unwrap());
        click(&c.0, button);
        c
    }

    fn is_original(&self) -> bool {
        let live = self.steam.live();
        let same = fs::read(&live).is_ok_and(|b| b == fs::read(FAKE).unwrap())
            && fs::metadata(&live).unwrap().modified().unwrap() == self.written;
        same && !self.leftovers()
    }

    fn leftovers(&self) -> bool {
        ["original", "new", "old"].iter().any(|e| {
            self.steam
                .live()
                .with_extension(format!("exe.{e}"))
                .exists()
        })
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = self.steam.kill();
    }
}

fn click(c: &Child, button: usize) {
    until("the menu", 10, || dialog_of(c.id()).is_some());
    let dialog = dialog_of(c.id()).unwrap();
    until("the menu to close", 10, || {
        unsafe { PostMessageW(dialog, 0x466, button, 0) };
        sleep(Duration::from_millis(50));
        dialog_of(c.id()) != Some(dialog)
    });
}

#[test]
fn starts_restarts_and_exits_steam() {
    let f = Folder::new("session");
    let mut first = f.menu(LAUNCH);
    until("Steam", 10, || f.log() == "started -noverifyfiles\n");
    until("the replacement", 10, || {
        f.root.join("webhelper_minimal.txt").exists()
    });
    assert!(f.steam.swapped());

    fs::remove_file(f.root.join("webhelper_minimal.txt")).unwrap_or_default();
    let mut second = f.menu(RESTART);
    until("the first launcher to finish", 20, || first.ended());
    until("Steam again", 20, || {
        f.log() == "started -noverifyfiles\nasked to close\nstarted -noverifyfiles\n"
    });
    assert!(f.steam.swapped());

    let mut third = f.menu(EXIT);
    until("both launchers to finish", 20, || {
        second.ended() && third.ended()
    });
    assert!(!f.steam.running());
    assert!(f.is_original(), "Steam's own webhelper must be back");
}

#[test]
fn normal_shortcut_gets_the_normal_webhelper_after_a_crash() {
    let f = Folder::new("crash");
    let mut launcher = f.menu(LAUNCH);
    until("the replacement", 10, || {
        f.root.join("webhelper_minimal.txt").exists()
    });
    launcher.0.kill().unwrap();
    launcher.0.wait().unwrap();
    f.steam.kill().unwrap();
    assert!(f.steam.wait_closed(Duration::from_secs(5)));
    sleep(Duration::from_millis(500));
    assert!(f.steam.swapped());

    let mut steam = Command::new(f.steam.exe()).spawn().unwrap();
    until("Steam's own webhelper", 10, || {
        f.log().contains("own webhelper")
    });
    assert!(
        f.log()
            .contains(&format!("own webhelper -steampid={} ", steam.id()))
            && f.log().contains(" two words\n")
    );
    sleep(Duration::from_millis(300));
    f.steam.ask_to_close().unwrap();
    steam.wait().unwrap();
    assert!(f.log().ends_with("webhelper ended with 7\n"), "{}", f.log());
    assert!(!f.steam.swapped());
    f.steam.restore().unwrap();
    assert!(f.is_original());
}

#[test]
fn can_end_a_steam_that_does_not_close() {
    let f = Folder::new("stubborn");
    fs::write(f.root.join("stubborn"), "").unwrap();
    let mut steam = Command::new(f.steam.exe()).spawn().unwrap();
    until("Steam", 10, || f.steam.running());
    let mut c = f.menu(EXIT);
    until("the question", 40, || dialog_of(c.0.id()).is_some());
    assert!(f.steam.running() && f.alias().running());
    click(&c.0, 1001);
    until("Steam to end", 10, || c.ended());
    assert!(steam.try_wait().unwrap().is_some());
}

#[test]
fn keeps_the_newest_original() {
    let f = Folder::new("files");
    let ours = f.steam.program();
    for _ in 0..2 {
        f.steam.swap(&ours).unwrap();
        assert!(f.steam.swapped());
    }
    f.steam.restore().unwrap();
    assert!(f.is_original());
    f.steam.swap(&ours).unwrap();
    fs::write(f.steam.live(), "a newer webhelper").unwrap();
    f.steam.restore().unwrap();
    assert_eq!(fs::read(f.steam.live()).unwrap(), b"a newer webhelper");
    assert!(!f.leftovers());
    fs::copy(OURS, f.steam.live()).unwrap();
    assert!(f.steam.restore().is_err());
}

#[test]
fn installs_and_uninstalls() {
    let f = Folder::new("install");
    fs::remove_file(f.steam.program()).unwrap();
    fs::rename(
        f.steam.live(),
        f.steam.live().with_extension("exe.original"),
    )
    .unwrap();
    fs::copy(OURS, f.steam.live()).unwrap();

    let places = Places {
        shortcuts: vec![f.root.join("test.lnk")],
        registry_key: r"Software\SteamRustHelperTest".into(),
    };
    let found = setup::find(&format!("\"{}\"", f.steam.live().display())).unwrap();
    assert_eq!(found, f.steam);
    assert_eq!(
        setup::find(&f.steam.live().parent().unwrap().display().to_string()).unwrap(),
        f.steam
    );
    assert!(setup::find(r"C:\Windows\steamwebhelper.exe").is_err());

    setup::install(&found, Path::new(OURS), &places).unwrap();
    assert!(f.is_original());
    assert!(is_ours(&f.steam.program()).unwrap());
    let link = fs::read(&places.shortcuts[0]).unwrap();
    let target: Vec<u8> = "SteamRustHelper.exe"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert!(link.windows(target.len()).any(|w| w == target));
    let command = get_registry(&places.registry_key, "UninstallString").unwrap();
    assert_eq!(
        command,
        format!("\"{}\" /uninstall", f.steam.program().display())
    );

    setup::uninstall(&found, &places).unwrap();
    assert!(
        !places.shortcuts[0].exists()
            && get_registry(&places.registry_key, "UninstallString").is_none()
    );
    assert!(f.is_original());
}

#[test]
fn offers_to_stop_running_games() {
    let f = Folder::new("games");
    let library = Folder::new("games library").root.clone();
    fs::create_dir_all(f.root.join("steamapps")).unwrap();
    let list = format!(
        "\"libraryfolders\"\n{{\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
        library.display().to_string().replace('\\', r"\\")
    );
    fs::write(f.root.join(r"steamapps\libraryfolders.vdf"), list).unwrap();
    let start = |folder: PathBuf| {
        fs::create_dir_all(&folder).unwrap();
        fs::copy(FAKE, folder.join("game.exe")).unwrap();
        Launcher(Command::new(folder.join("game.exe")).spawn().unwrap())
    };
    let mut first = start(f.root.join(r"steamapps\common\First Game\bin"));
    let mut second = start(library.join(r"steamapps\common\Second Game"));
    let mut unrelated = start(f.root.join("elsewhere"));
    assert_eq!(f.steam.game_names(), ["First Game", "Second Game"]);
    let mut steam = Launcher(Command::new(f.steam.exe()).spawn().unwrap());
    until("Steam", 10, || f.steam.running());

    let answer = |button| {
        let c = f.menu(EXIT);
        click(&c.0, button);
        c
    };
    let mut cancelled = answer(2);
    until("the launcher to finish", 10, || cancelled.ended());
    assert!(!steam.ended() && !first.ended() && !second.ended());

    let mut stopped = answer(1000);
    until("the launcher to finish", 20, || stopped.ended());
    assert!(steam.ended() && first.ended() && second.ended());
    assert!(!unrelated.ended());

    let mut first = start(f.root.join(r"steamapps\common\First Game\bin"));
    let mut steam = Launcher(Command::new(f.steam.exe()).spawn().unwrap());
    until("Steam", 10, || f.steam.running());
    let mut left = answer(1001);
    until("the launcher to finish", 20, || left.ended());
    assert!(steam.ended() && !first.ended());
}
