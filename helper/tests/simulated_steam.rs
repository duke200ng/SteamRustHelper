use minimal_webhelper::{
    ipc::{name_from, Stream, CLIENT_CAPACITY, MASTER_CAPACITY},
    wire::{fields, text, Field, Js, Message, Record},
};
use std::{
    collections::HashMap,
    ffi::c_void,
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    ptr,
    sync::{
        atomic::{AtomicU32, Ordering},
        PoisonError, RwLock,
    },
    thread::sleep,
    time::{Duration, Instant},
};

type Hwnd = *mut c_void;
#[link(name = "user32")]
extern "system" {
    fn FindWindowExW(parent: Hwnd, after: Hwnd, class: *const u16, title: *const u16) -> Hwnd;
    fn GetWindowThreadProcessId(h: Hwnd, pid: *mut u32) -> u32;
    fn GetDlgItem(h: Hwnd, id: i32) -> Hwnd;
    fn SendMessageW(h: Hwnd, m: u32, w: usize, l: isize) -> isize;
    fn PostMessageW(h: Hwnd, m: u32, w: usize, l: isize) -> i32;
    fn IsWindowVisible(h: Hwnd) -> i32;
    fn IsIconic(h: Hwnd) -> i32;
    fn IsWindowEnabled(h: Hwnd) -> i32;
}

const LAUNCH: i32 = 1;
const SEARCH: i32 = 100;
const LIST: i32 = 101;
const INSTALLED: i32 = 102;
const EXIT: i32 = 103;
const STATUS: i32 = 104;
static SCREEN: RwLock<()> = RwLock::new(());
const LIMIT: Duration = Duration::from_secs(10);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(start.elapsed() < LIMIT, "timed out waiting for {what}");
        sleep(Duration::from_millis(5));
    }
}

fn window_of(pid: u32, class: &str) -> Option<Hwnd> {
    let (class, mut h) = (wide(class), ptr::null_mut());
    loop {
        h = unsafe { FindWindowExW(ptr::null_mut(), h, class.as_ptr(), ptr::null()) };
        if h.is_null() {
            return None;
        }
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(h, &mut owner) };
        if owner == pid {
            return Some(h);
        }
    }
}

struct Steam {
    stand_in: Child,
    helper: Child,
    window: Hwnd,
    master: Stream,
    client: (Stream, Stream),
    callbacks: HashMap<String, u64>,
    in_progress: Vec<Js>,
    log: PathBuf,
}

fn connect(master: &Stream, pid: u32) -> (Stream, Stream) {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let reply_name = format!(
        "MinimalWebhelperTestReply_{pid}_{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let reply = Stream::open(&reply_name, MASTER_CAPACITY).unwrap();
    let mut b = Vec::new();
    for v in [1u32, 1, pid] {
        b.extend(v.to_le_bytes());
    }
    b.extend(reply_name.as_bytes());
    b.resize(76, 0);
    master.write_all(&b).unwrap();
    let mut b = [0; 72];
    reply.read_exact(&mut b).unwrap();
    assert_eq!(b[..4], 2u32.to_le_bytes());
    let name = name_from(&b[8..]).unwrap();
    let open = |side| {
        let s = Stream::open(&format!("{name}_{side}"), CLIENT_CAPACITY).unwrap();
        assert!(!s.created, "the helper must create the client streams");
        s
    };
    (open("client"), open("server"))
}

fn next(s: &Stream) -> Record {
    until("a message from the helper", || s.read_record().unwrap())
}

fn call(r: &Record) -> (String, Vec<Js>) {
    assert_eq!(r.id, 113);
    let (mut name, mut args) = (String::new(), Vec::new());
    for (n, v) in fields(&r.body).unwrap() {
        match (n, v) {
            (3, Field::Bytes(b)) => name = text(b),
            (4, Field::Bytes(b)) => args.push(Js::decode(b).unwrap()),
            _ => {}
        }
    }
    (name, args)
}

fn create_browser(streams: &(Stream, Stream), request: u64) -> u32 {
    let body = Message::default().int(1, request).0;
    streams
        .0
        .write_record(&Record {
            id: 3,
            browser: u32::MAX,
            body,
        })
        .unwrap();
    let (response, ready) = (next(&streams.1), next(&streams.1));
    assert_eq!((response.id, ready.id), (91, 93));
    let h = response.browser;
    assert_eq!(
        response.body,
        Message::default().int(1, u64::from(h)).int(2, request).0
    );
    assert_eq!(ready.body, Message::default().int(1, u64::from(h)).0);
    h
}

fn app(appid: u64, name: &str, kind: u64, owned: u64, installed: u64) -> Vec<u8> {
    let local = Message::default().int(6, installed).0;
    let other_pc = Message::default().int(1, 7001).int(6, 1).0;
    Message::default()
        .int(1, appid)
        .bytes(2, name.as_bytes())
        .int(4, 1)
        .int(5, owned)
        .int(7, kind)
        .bytes(43, &local)
        .bytes(43, &other_pc)
        .0
}

impl Steam {
    fn start() -> Steam {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("logs{}", NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(&dir).unwrap();
        let stand_in = Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pid = stand_in.id();
        let helper = Command::new(env!("CARGO_BIN_EXE_SteamRustHelper"))
            .args([
                "-nocrashdialog".into(),
                format!("-steampid={pid}"),
                format!("-logdir={}", dir.display()),
            ])
            .spawn()
            .unwrap();
        let window = until("the window", || {
            window_of(helper.id(), "MinimalSteamWebhelper")
        });
        let master = Stream::open(
            &format!("SteamChrome_MasterStream_spid{pid}"),
            MASTER_CAPACITY,
        )
        .unwrap();
        assert!(!master.created);
        let client = connect(&master, pid);
        Steam {
            stand_in,
            helper,
            window,
            master,
            client,
            callbacks: HashMap::new(),
            in_progress: Vec::new(),
            log: dir.join("webhelper_minimal.txt"),
        }
    }

    fn send(&self, id: u32, body: Message) {
        self.client
            .0
            .write_record(&Record {
                id,
                browser: 65536,
                body: body.0,
            })
            .unwrap();
    }

    fn event(&self, name: &str, args: &[Js]) {
        self.resolve(self.callbacks[name], args);
    }

    fn resolve(&self, handle: u64, args: &[Js]) {
        let m = Message::default()
            .int(1, 65536)
            .int(2, 65536)
            .int(3, handle);
        self.send(33, args.iter().fold(m, |m, a| m.bytes(4, &a.encode())));
    }

    fn expect(&self, name: &str) -> Vec<Js> {
        let (got, args) = call(&next(&self.client.1));
        assert_eq!(got, name);
        args
    }

    fn sign_in(&mut self) {
        self.send(44, Message::default().int(1, 65536));
        assert_eq!(create_browser(&self.client, 7), 65536);
        let names = [
            "User.RegisterForLoginStateChange",
            "Apps.RegisterForGameActionStart",
            "Apps.RegisterForGameActionEnd",
            "Apps.RegisterForGameActionTaskChange",
            "Apps.RegisterForGameActionUserRequest",
            "Apps.RegisterForGameActionShowError",
            "Apps.RegisterForAppOverviewChanges",
            "User.RegisterForShutdownState",
            "User.RegisterForShutdownFailed",
        ];
        for n in names {
            self.send(
                36,
                Message::default()
                    .int(1, 65536)
                    .bytes(2, n.as_bytes())
                    .int(3, 2),
            );
        }
        for n in names {
            let args = self.expect(n);
            let [Js::Function(f)] = args[..] else {
                panic!("{n}: {args:?}")
            };
            self.callbacks.insert(n.into(), f);
        }
        for channel in ["JumpList", "PostToSteamUI"] {
            let args = self.expect("Messaging.RegisterForMessages");
            let [Js::Str(name), Js::Function(f)] = &args[..] else {
                panic!("{args:?}")
            };
            assert_eq!(name, channel);
            self.callbacks.insert(channel.into(), *f);
        }
        assert_eq!(self.expect("UI.NotifyLoginWindowShown"), []);
        self.login_state(4);
        self.wait_status("Loading the library");
        self.login_state(5);
        self.expect_startup_finished();
        let list = [
            app(400, "Portal", 1, 1, 1),
            app(20, "alpha", 1, 1, 1),
            app(620, "Portal 2", 1, 1, 0),
            app(7, "Some DLC", 4, 1, 1),
            app(8, "Not owned", 1, 0, 1),
        ];
        self.overview(
            list.iter()
                .fold(Message::default(), |m, a| m.bytes(1, a))
                .int(3, 1)
                .int(4, 1),
        );
    }

    fn login_state(&self, state: i32) {
        let args = [
            Js::str("user"),
            Js::Int(state),
            Js::Int(1),
            Js::Int(0),
            Js::Num(0.0),
            Js::str(""),
            Js::Bool(false),
        ];
        self.event("User.RegisterForLoginStateChange", &args);
    }

    fn expect_startup_finished(&self) {
        assert_eq!(self.expect("UI.NotifyAppInitialized"), []);
        let args = self.expect("UI.NotifyStartupPainted");
        assert_eq!(
            args[..3],
            [Js::str("main window"), Js::Bool(true), Js::Bool(false)]
        );
        assert!(args[3].get("resolve").is_some() && args[3].get("reject").is_some());
        let resolve = |args: Vec<Js>| match args[0].get("resolve") {
            Some(Js::Function(f)) => *f,
            _ => panic!("{args:?}"),
        };
        let active = resolve(self.expect("Apps.GetActiveGameActions"));
        self.resolve(active, &[Js::Array(self.in_progress.clone())]);
        let setting = resolve(self.expect("WebChat.GetSignIntoFriendsOnStart"));
        self.resolve(setting, &[Js::Bool(true)]);
        let connection = resolve(self.expect("SharedConnection.AllocateSharedConnection"));
        self.resolve(connection, &[Js::Uint(9)]);
        let args = self.expect("SharedConnection.RegisterOnLogonInfoChanged");
        let [Js::Int(9), Js::Function(logon)] = args[..] else {
            panic!("{args:?}")
        };
        let info = Js::Object(vec![("bLoggedOn".into(), Js::Bool(true))]);
        self.resolve(logon, &[info]);
        assert_eq!(
            self.expect("SharedConnection.SendMsg"),
            [Js::Int(9), Js::str("zAIAgAAAAAAIASgAOAFAAA==")]
        );
        let states = self.expect("SharedConnection.SendMsgAndAwaitBinaryResponse");
        assert_eq!(states[0], Js::Int(9));
    }

    fn overview(&self, m: Message) {
        self.event("Apps.RegisterForAppOverviewChanges", &[Js::Bytes(m.0)]);
    }

    fn control(&self, id: i32) -> Hwnd {
        unsafe { GetDlgItem(self.window, id) }
    }

    fn rows(&self) -> Vec<String> {
        let list = self.control(LIST);
        unsafe {
            let n = SendMessageW(list, 0x18b, 0, 0);
            (0..n as usize)
                .map(|i| {
                    let mut b = vec![0u16; SendMessageW(list, 0x18a, i, 0) as usize + 1];
                    SendMessageW(list, 0x189, i, b.as_mut_ptr() as isize);
                    String::from_utf16_lossy(&b[..b.len() - 1])
                })
                .collect()
        }
    }

    fn wait_rows(&self, want: &[&str]) {
        until(&format!("rows {want:?}"), || {
            (self.rows() == want).then_some(())
        });
    }

    fn wait_status(&self, want: &str) {
        until(&format!("status {want:?}"), || {
            let mut b = [0u16; 256];
            let n = unsafe {
                SendMessageW(self.control(STATUS), 0xd, b.len(), b.as_mut_ptr() as isize)
            };
            String::from_utf16_lossy(&b[..n as usize])
                .contains(want)
                .then_some(())
        });
    }

    fn click(&self, id: i32) {
        unsafe { PostMessageW(self.control(id), 0xf5, 0, 0) };
    }

    fn search(&self, s: &str) {
        unsafe { SendMessageW(self.control(SEARCH), 0xc, 0, wide(s).as_ptr() as isize) };
    }

    fn action(&self, kind: &str, rest: &[&str]) {
        let args: Vec<Js> = [Js::Uint(1), Js::str("400"), Js::str("LaunchApp")]
            .into_iter()
            .chain(rest.iter().map(|s| Js::str(s)))
            .collect();
        self.event(&format!("Apps.RegisterForGameAction{kind}"), &args);
    }

    fn answer(&self, button: usize) {
        let dialog = until("a question", || window_of(self.helper.id(), "#32770"));
        until("the question to close", || {
            unsafe { PostMessageW(dialog, 0x466, button, 0) };
            sleep(Duration::from_millis(50));
            window_of(self.helper.id(), "#32770")
                .is_none()
                .then_some(())
        });
    }

    fn exit_from_tray(&self) {
        self.event(
            "JumpList",
            &[Js::str("JumpList"), Js::str("Open"), Js::str("{}")],
        );
        let args = self.expect("Messaging.PostMessage");
        assert_eq!(
            args[..3],
            [Js::str("Jumplist"), Js::str("Rendered"), Js::str("")]
        );
        let menu = until("the tray menu", || {
            window_of(self.helper.id(), "#32768").filter(|m| unsafe { IsWindowVisible(*m) } != 0)
        });
        for key in [0x26, 0x0d] {
            unsafe { PostMessageW(menu, 0x100, key, 0) };
        }
    }

    fn wait_exit(&mut self) -> i32 {
        let helper = &mut self.helper;
        until("the helper to exit", || helper.try_wait().unwrap())
            .code()
            .unwrap()
    }
}

impl Drop for Steam {
    fn drop(&mut self) {
        for c in [&mut self.helper, &mut self.stand_in] {
            let _ = c.kill();
            let _ = c.wait();
        }
        if std::thread::panicking() {
            eprintln!(
                "helper log:\n{}",
                fs::read_to_string(&self.log).unwrap_or_default()
            );
        }
    }
}

#[test]
fn shows_first_launch_setup() {
    let _screen = SCREEN.read().unwrap_or_else(PoisonError::into_inner);
    let mut s = Steam::start();
    s.in_progress = vec![Js::Object(vec![
        ("nGameActionID".into(), Js::Uint(1)),
        ("gameid".into(), Js::str("400")),
        ("strActionName".into(), Js::str("LaunchApp")),
        ("strTaskName".into(), Js::str("RunningInstallScript")),
        ("strTaskDetails".into(), Js::str(".NET 4.5.2")),
    ])];
    s.sign_in();
    s.wait_rows(&["alpha", "Portal"]);
    let installing = "first-time setup, installing .NET 4.5.2";
    s.login_state(5);
    s.wait_status(&format!("Starting Portal (0:03): {installing}"));
    s.wait_status(&format!("Starting Portal (0:04): {installing}"));
    s.action("TaskChange", &["ProcessingShaderCache", ""]);
    let args = s.expect("Apps.GetGameActionDetails");
    let [Js::Int(1), Js::Function(details)] = args[..] else {
        panic!("{args:?}")
    };
    let progress = Js::Object(vec![
        ("nGameActionID".into(), Js::Uint(1)),
        ("strNumDone".into(), Js::str("30")),
        ("strNumTotal".into(), Js::str("120")),
    ]);
    s.resolve(details, &[progress]);
    s.wait_status("preparing shaders, 25%");
    s.action("TaskChange", &["CreatingProcess", ""]);
    s.wait_status("opening the game");
    s.event("Apps.RegisterForGameActionEnd", &[Js::Uint(1)]);
    s.wait_status("Portal was not started");
}

#[test]
fn lists_searches_and_launches() {
    let _screen = SCREEN.read().unwrap_or_else(PoisonError::into_inner);
    let mut s = Steam::start();
    s.sign_in();
    s.wait_rows(&["alpha", "Portal"]);
    s.search("port");
    s.wait_rows(&["Portal"]);
    s.click(LAUNCH);
    assert_eq!(
        s.expect("Apps.RunGame"),
        [Js::str("400"), Js::str(""), Js::Int(-1), Js::Int(100)]
    );

    s.event(
        "Apps.RegisterForGameActionStart",
        &[
            Js::Uint(1),
            Js::str("400"),
            Js::str("LaunchApp"),
            Js::Int(100),
        ],
    );
    s.wait_status("Starting Portal");
    for step in ["ShowInterstitials", "CreatingProcess"] {
        s.action("TaskChange", &[step, ""]);
        s.action("UserRequest", &[step, ""]);
        assert_eq!(
            s.expect("Apps.ContinueGameAction"),
            [Js::Int(1), Js::str(step)]
        );
    }
    s.action("TaskChange", &["Completed", ""]);
    s.event("Apps.RegisterForGameActionEnd", &[Js::Uint(1)]);
    s.wait_status("Portal is running");

    let display = |appid: u64, name: &str, status: u64| {
        let local = Message::default().int(3, status).int(6, 1).0;
        let m = Message::default()
            .int(1, appid)
            .bytes(2, name.as_bytes())
            .int(4, 1)
            .int(5, 1)
            .int(7, 1)
            .bytes(43, &local);
        s.overview(Message::default().bytes(1, &m.0));
    };
    display(400, "Portal", 11);
    display(400, "Portal", 4);
    display(20, "alpha", 4);
    sleep(Duration::from_millis(200));
    s.wait_status("Portal is running");
    display(400, "Portal", 11);
    s.wait_status("alpha is running");
    display(20, "alpha", 11);
    s.wait_status("alpha closed");

    for (error, status) in [
        ("AppError_16", "Portal is already running"),
        ("AppError_12", "did not start: not enough free disk space"),
        ("AppError_99", "did not start: app"),
    ] {
        s.action("ShowError", &[error, ""]);
        s.action("TaskChange", &["Failed", ""]);
        s.wait_status(status);
        sleep(Duration::from_millis(100));
        s.wait_status(status);
    }

    s.search("");
    s.click(INSTALLED);
    s.wait_rows(&["alpha", "Portal", "Portal 2  (not installed)"]);
    s.search("portal 2");
    s.wait_rows(&["Portal 2  (not installed)"]);
    assert_eq!(unsafe { IsWindowEnabled(s.control(LAUNCH)) }, 0);
    s.overview(
        Message::default()
            .bytes(1, &app(620, "Portal 2", 1, 1, 1))
            .int(2, 20),
    );
    s.wait_rows(&["Portal 2"]);
    s.search("");
    s.wait_rows(&["Portal", "Portal 2"]);

    s.click(EXIT);
    assert_eq!(s.expect("User.StartShutdown"), [Js::Bool(true)]);
}

#[test]
fn asks_the_user_when_steam_does() {
    let _screen = SCREEN.read().unwrap_or_else(PoisonError::into_inner);
    let mut s = Steam::start();
    s.sign_in();
    for (request, details, button, reply) in [
        ("KickingOtherSession", "", 1000, "KickOtherSession"),
        ("SynchronizingCloud", "cloudconflict", 1001, "KeepRemote"),
        ("SomethingNew", "", 1000, "SomethingNew"),
    ] {
        s.action("UserRequest", &[request, details]);
        s.answer(button);
        assert_eq!(
            s.expect("Apps.ContinueGameAction"),
            [Js::Int(1), Js::str(reply)]
        );
    }
    s.action("UserRequest", &["KickingOtherSession", ""]);
    s.answer(2);
    assert_eq!(s.expect("Apps.CancelGameAction"), [Js::Int(1)]);

    let resolver = |args: &[Js]| {
        assert_eq!(args[0], Js::Int(400));
        let Some(Js::Function(f)) = args[1].get("resolve") else {
            panic!("{args:?}")
        };
        *f
    };
    let object =
        |p: &[(&str, Js)]| Js::Object(p.iter().map(|(k, v)| (k.to_string(), v.clone())).collect());
    s.action("UserRequest", &["ShowLaunchOption", ""]);
    let f = resolver(&s.expect("Apps.GetLaunchOptionsForApp"));
    let option = |i, label| {
        object(&[
            ("nIndex", Js::Int(i)),
            ("strDescription", Js::str(label)),
            ("strGameName", Js::str("Portal")),
        ])
    };
    s.resolve(f, &[Js::Array(vec![option(0, ""), option(3, "Safe mode")])]);
    s.answer(1001);
    assert_eq!(
        s.expect("Apps.ContinueGameAction"),
        [Js::Int(1), Js::str("3")]
    );

    s.action("UserRequest", &["ShowEula", ""]);
    let f = resolver(&s.expect("Apps.LoadEula"));
    s.resolve(
        f,
        &[Js::Array(vec![object(&[
            ("id", Js::str("400_eula_0")),
            ("url", Js::str("http://example.invalid/eula")),
            ("version", Js::Int(2)),
        ])])],
    );
    s.answer(1000);
    assert_eq!(
        s.expect("Apps.MarkEulaAccepted"),
        [Js::Int(400), Js::str("400_eula_0"), Js::Int(2)]
    );
    assert_eq!(
        s.expect("Apps.ContinueGameAction"),
        [Js::Int(1), Js::str("ShowEula")]
    );
}

#[test]
fn serves_overlay_clients_and_ends_when_told() {
    let _screen = SCREEN.read().unwrap_or_else(PoisonError::into_inner);
    let mut s = Steam::start();
    s.sign_in();
    let overlay = connect(&s.master, 4_000_000);
    assert_eq!(create_browser(&overlay, 1), 131073);
    overlay
        .0
        .write_record(&Record {
            id: 62,
            browser: 131073,
            body: Message::default().int(1, 131073).0,
        })
        .unwrap();
    assert_eq!(
        next(&overlay.1),
        Record {
            id: 87,
            browser: 131073,
            body: Message::default().int(1, 131073).0
        }
    );
    let command = |words: &[u32]| {
        words
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect::<Vec<u8>>()
    };
    s.master.write_all(&command(&[3, 4_000_000])).unwrap();

    unsafe { PostMessageW(s.window, 0x10, 0, 0) };
    until("the window to hide", || {
        (unsafe { IsWindowVisible(s.window) } == 0).then_some(())
    });
    assert!(
        s.helper.try_wait().unwrap().is_none(),
        "closing the window must not end the helper"
    );

    s.master.write_all(&command(&[4])).unwrap();
    assert_eq!(s.wait_exit(), 0);
}

#[test]
fn ends_when_steam_ends_or_corrupts_the_stream() {
    let _screen = SCREEN.read().unwrap_or_else(PoisonError::into_inner);
    let mut s = Steam::start();
    s.stand_in.kill().unwrap();
    assert_eq!(s.wait_exit(), 0);

    let mut s = Steam::start();
    s.client.0.write_all(&[0xff; 12]).unwrap();
    assert_eq!(s.wait_exit(), 1);
}

#[test]
fn tray_icon_shows_the_window_and_exits_steam() {
    let _screen = SCREEN.write().unwrap_or_else(PoisonError::into_inner);
    let mut s = Steam::start();
    unsafe { PostMessageW(s.window, 0x10, 0, 0) };
    until("the window to minimize", || {
        (unsafe { IsIconic(s.window) } != 0).then_some(())
    });
    s.sign_in();
    s.wait_rows(&["alpha", "Portal"]);
    unsafe { PostMessageW(s.window, 0x10, 0, 0) };
    until("the window to hide", || {
        (unsafe { IsWindowVisible(s.window) } == 0).then_some(())
    });
    s.event(
        "PostToSteamUI",
        &[
            Js::str("PostToSteamUI"),
            Js::str("show-main-window"),
            Js::str(""),
        ],
    );
    until("the window to return", || {
        (unsafe { IsWindowVisible(s.window) != 0 && IsIconic(s.window) == 0 }).then_some(())
    });

    let status = |s: &Steam, client: u64, status: u64| {
        let local = Message::default().int(1, client).int(3, status).int(6, 1).0;
        let m = Message::default()
            .int(1, 400)
            .bytes(2, b"Portal")
            .int(4, 1)
            .int(5, 1)
            .int(7, 1)
            .bytes(43, &local);
        s.overview(Message::default().bytes(1, &m.0));
    };
    status(&s, 0, 4);
    s.exit_from_tray();
    s.answer(2);
    s.wait_status("Exit cancelled");

    s.exit_from_tray();
    s.answer(1000);
    assert_eq!(
        s.expect("Apps.TerminateApp"),
        [Js::str("400"), Js::Bool(false)]
    );
    s.wait_status("Stopping Portal");
    status(&s, 0, 36);
    sleep(Duration::from_millis(300));
    assert!(s.client.1.read_record().unwrap().is_none());
    status(&s, 0, 11);
    assert_eq!(s.expect("User.StartShutdown"), [Js::Bool(true)]);

    status(&s, 0, 4);
    s.exit_from_tray();
    s.answer(1001);
    assert_eq!(s.expect("User.StartShutdown"), [Js::Bool(true)]);

    status(&s, 5, 4);
    s.exit_from_tray();
    assert_eq!(s.expect("User.StartShutdown"), [Js::Bool(true)]);
    let waiting = |force| {
        s.event(
            "User.RegisterForShutdownState",
            &[Js::Int(2), Js::Int(400), Js::Bool(force)],
        )
    };
    for _ in 0..50 {
        waiting(false);
    }
    s.wait_status("Waiting for Portal to close");
    s.event(
        "User.RegisterForShutdownFailed",
        &[Js::Int(0), Js::Int(400), Js::Bool(false)],
    );
    s.wait_status("Close Portal first");
    waiting(true);
    s.wait_status("Waiting for Portal to close");
    s.exit_from_tray();
    assert_eq!(s.expect("User.ForceShutdown"), []);
}
