use crate::wire::{base64, fields, push_u32s, text, Field, Js, Message, Record};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::{Duration, Instant},
};

mod id {
    pub const BROWSER_CREATE: u32 = 3;
    pub const JS_EXECUTE_CALLBACK: u32 = 33;
    pub const JS_REGISTER_METHOD: u32 = 36;
    pub const SET_PID_SHUTTING_DOWN: u32 = 62;
    pub const SCREEN_DPI: u32 = 65;
    pub const ACK_PID_SHUTTING_DOWN: u32 = 87;
    pub const ACK_SCREEN_DPI: u32 = 88;
    pub const BROWSER_CREATE_RESPONSE: u32 = 91;
    pub const BROWSER_READY: u32 = 93;
    pub const JS_METHOD_CALL: u32 = 113;
}

const NOT_STARTED: i64 = 0;
const NEEDS_LOGIN: i64 = 1;
const WAITING_FOR_NETWORK: i64 = 2;
const WAITING_FOR_SERVER: i64 = 3;
const LOADING_LIBRARY: i64 = 4;
const LOGGED_ON: i64 = 5;
const SHUTTING_DOWN: i64 = 6;
const APP_TYPE_GAME: u64 = 1;
const APP_TYPE_APPLICATION: u64 = 2;
const LAUNCH_SOURCE: i32 = 100;
const REGISTRATION_WAIT: Duration = Duration::from_secs(5);
const LIBRARY_WAIT: Duration = Duration::from_secs(8);
const FRIENDS_RETRY: Duration = Duration::from_secs(5);
const STOP_WAIT: Duration = Duration::from_secs(20);
const RUNNING: [u64; 2] = [4, 36];

const SHOW_TIME_AFTER: u64 = 3;

const EXIT_ACTION: i64 = -1;
const STOP_GAME: &str = "stop";
const LEAVE_GAME: &str = "leave";
const APP_RUNNING: usize = 16;
const APP_ERRORS: [&str; 54] = [
    "no error",
    "unknown error",
    "update paused",
    "update canceled",
    "update suspended",
    "no licenses",
    "not connected to steam",
    "connection time out",
    "content still encrypted",
    "app configuration unavailable",
    "disk read error",
    "disk write error",
    "not enough free disk space",
    "corrupt content files",
    "waiting for install disc",
    "invalid install path",
    "app running",
    "missing shared content",
    "not installed",
    "update required",
    "busy",
    "content servers unreachable",
    "invalid app configuration",
    "invalid depot configuration",
    "manifest unavailable",
    "app not released",
    "region restricted",
    "corrupt content cache",
    "missing executable",
    "invalid platform",
    "unsupported file system",
    "corrupt update files",
    "downloads disabled",
    "shared library locked",
    "purchase pending",
    "other session playing",
    "corrupt download",
    "corrupt disk",
    "missing file privileges",
    "content file locked",
    "content unavailable",
    "the executable requires a 64bit operating system",
    "missing downloaded files",
    "not enough disk space free for user - check OS disk quota settings",
    "site license locked",
    "parental control blocked",
    "create process failed",
    "Steam client outdated",
    "allowed playtime exceeded",
    "Steam files corrupt",
    "missing content files",
    "compatibility tool configuration failed",
    "unmounted install path",
    "invalid install disk",
];

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub appid: u32,
    pub name: String,
    pub gameid: String,
    pub installed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Eula {
    id: Js,
    version: Js,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prompt {
    pub action: i64,
    appid: u32,
    pub game: String,
    pub text: String,
    pub choices: Vec<(String, String)>,
    pub eulas: Vec<Eula>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Games(Vec<App>),
    Status(String),
    Prompt(Prompt),
    TrayMenu,
    ShowWindow,
    CanForceExit(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Launch(String),
    Answer {
        prompt: Prompt,
        reply: Option<String>,
    },
    ExitSteam,
    ForceExit,
}

#[derive(Default, Debug)]
pub struct Output {
    pub records: Vec<Record>,
    pub events: Vec<Event>,
    pub log: Vec<String>,
}

#[derive(Clone)]
enum Callback {
    LoginState,
    Overview,
    ActionStart,
    TaskChange,
    UserRequest,
    ShowError,
    ActionEnd,
    ShutdownState,
    ShutdownFailed,
    TrayMessage,
    WindowMessage,
    LaunchOptions { action: i64, appid: u32 },
    Eulas { action: i64, appid: u32 },
    LoadFailed { action: i64, what: &'static str },
    ActiveActions,
    ActionDetails,
    FriendsSetting,
    FriendsConnection,
    FriendsLogon { connection: i32 },
    Rejected { what: &'static str },
    Ignored,
}

struct Launch {
    action: i64,
    gameid: String,
    task: String,
    details: String,
    percent: Option<i64>,
    since: Option<Instant>,
    seconds: u64,
}

impl Launch {
    fn downloads(&self) -> bool {
        matches!(
            self.task.as_str(),
            "DownloadingDepots" | "DownloadingWorkshop" | "ProcessingShaderCache"
        )
    }

    fn text(&self, name: &str) -> String {
        let mut text = format!("Starting {name}");
        if self.seconds >= SHOW_TIME_AFTER {
            text += &format!(" ({}:{:02})", self.seconds / 60, self.seconds % 60);
        }
        let step = match self.task.as_str() {
            "" => return text,
            "RunningInstallScript" if self.details.is_empty() => {
                "first-time setup, can take minutes".to_owned()
            }
            "RunningInstallScript" => format!("first-time setup, installing {}", self.details),
            "UpdatingAppInfo" => "updating game information".to_owned(),
            "SynchronizingCloud" => "syncing saves".to_owned(),
            "SynchronizingControllerConfig" => "syncing controller settings".to_owned(),
            "DownloadingDepots" => "downloading files".to_owned(),
            "DownloadingWorkshop" => "downloading workshop items".to_owned(),
            "ProcessingShaderCache" => "preparing shaders".to_owned(),
            "CreatingProcess" => "opening the game".to_owned(),
            "WaitingGameWindow" => "waiting for the game window".to_owned(),
            task => spaced(task),
        };
        text += &format!(": {step}");
        if let (true, Some(percent)) = (self.downloads(), self.percent) {
            text += &format!(", {percent}%");
        }
        text
    }
}

pub struct Session {
    launch: Option<Launch>,
    main: Option<(u32, Instant)>,
    offered: HashSet<String>,
    started: bool,
    announced: bool,
    login: i64,
    can_skip: bool,
    loading_since: Option<Instant>,
    next_function: u64,
    callbacks: HashMap<u64, Callback>,
    apps: BTreeMap<u32, App>,
    shutdown: Option<(i64, i64, bool)>,
    running: BTreeMap<u32, App>,
    status_shows_running: bool,
    friends_asked: Option<Instant>,
    friends_settled: bool,
    friends_online: bool,
    stopping: Option<Instant>,
    waiting: HashMap<i64, String>,
    out: Output,
}

#[derive(Default)]
pub struct BrowserHandles(u32);

impl BrowserHandles {
    fn next(&mut self) -> u32 {
        let i = self.0;
        self.0 += 1;
        (i + 1) << 16 | i
    }
}

fn record(id: u32, browser: u32, body: Message) -> Record {
    Record {
        id,
        browser,
        body: body.0,
    }
}

pub fn answer_basic(
    r: &Record,
    handles: &mut BrowserHandles,
    out: &mut Vec<Record>,
) -> Option<u32> {
    let ack = |id| {
        record(
            id,
            r.browser,
            Message::default().int(1, u64::from(r.browser)),
        )
    };
    match r.id {
        id::BROWSER_CREATE => {
            let request = fields(&r.body)?.iter().find_map(|(n, v)| match v {
                Field::Int(v) if *n == 1 => Some(*v),
                _ => None,
            })?;
            let h = handles.next();
            out.push(record(
                id::BROWSER_CREATE_RESPONSE,
                h,
                Message::default().int(1, u64::from(h)).int(2, request),
            ));
            out.push(record(
                id::BROWSER_READY,
                h,
                Message::default().int(1, u64::from(h)),
            ));
            return Some(h);
        }
        id::SET_PID_SHUTTING_DOWN => out.push(ack(id::ACK_PID_SHUTTING_DOWN)),
        id::SCREEN_DPI => out.push(ack(id::ACK_SCREEN_DPI)),
        _ => {}
    }
    None
}

const REGISTRATIONS: [(&str, Callback); 9] = [
    ("User.RegisterForLoginStateChange", Callback::LoginState),
    ("Apps.RegisterForGameActionStart", Callback::ActionStart),
    ("Apps.RegisterForGameActionEnd", Callback::ActionEnd),
    ("Apps.RegisterForGameActionTaskChange", Callback::TaskChange),
    (
        "Apps.RegisterForGameActionUserRequest",
        Callback::UserRequest,
    ),
    ("Apps.RegisterForGameActionShowError", Callback::ShowError),
    ("Apps.RegisterForAppOverviewChanges", Callback::Overview),
    ("User.RegisterForShutdownState", Callback::ShutdownState),
    ("User.RegisterForShutdownFailed", Callback::ShutdownFailed),
];

impl Default for Session {
    fn default() -> Self {
        Session {
            main: None,
            offered: HashSet::new(),
            started: false,
            announced: false,
            login: NOT_STARTED,
            can_skip: false,
            loading_since: None,
            next_function: 1,
            callbacks: HashMap::new(),
            apps: BTreeMap::new(),
            waiting: HashMap::new(),
            shutdown: None,
            running: BTreeMap::new(),
            launch: None,
            status_shows_running: false,
            friends_asked: None,
            friends_settled: false,
            friends_online: false,
            stopping: None,
            out: Output::default(),
        }
    }
}

impl Session {
    fn status(&mut self, s: impl Into<String>) {
        self.status_shows_running = false;
        self.out.events.push(Event::Status(s.into()));
    }

    fn show_launch(&mut self) {
        if let Some(l) = &self.launch {
            self.status(l.text(&self.game_name(&l.gameid)));
        }
    }

    fn launch_step(&mut self, action: i64, gameid: &str, task: &str, details: &str) {
        let launch = match self.launch.take().filter(|l| l.action == action) {
            Some(l) => Launch {
                percent: l.percent.filter(|_| l.task == task),
                task: task.to_owned(),
                details: details.to_owned(),
                ..l
            },
            None => Launch {
                action,
                gameid: gameid.to_owned(),
                task: task.to_owned(),
                details: details.to_owned(),
                percent: None,
                since: None,
                seconds: 0,
            },
        };
        self.launch = Some(launch);
        self.show_launch();
    }

    fn end_launch(&mut self, action: i64) -> Option<Launch> {
        self.launch.take_if(|l| l.action == action)
    }

    fn time_launch(&mut self, now: Instant) {
        let closing = self.stopping.is_some() || self.shutdown.is_some_and(|s| s.0 != 0);
        let Some(l) = self.launch.as_mut().filter(|_| !closing) else {
            return;
        };
        let since = *l.since.get_or_insert(now);
        let seconds = now.saturating_duration_since(since).as_secs();
        if seconds == l.seconds {
            return;
        }
        l.seconds = seconds;
        let (action, downloads) = (l.action, l.downloads());
        if seconds >= SHOW_TIME_AFTER {
            self.show_launch();
        }
        if downloads {
            let f = self.function(Callback::ActionDetails);
            self.call("Apps.GetGameActionDetails", &[Js::Int(action as i32), f]);
        }
    }

    fn call(&mut self, name: &str, args: &[Js]) {
        let Some((browser, _)) = self.main else {
            return;
        };
        let h = u64::from(browser);
        let body = Message::default()
            .int(1, h)
            .int(2, h)
            .bytes(3, name.as_bytes());
        let body = args.iter().fold(body, |m, a| m.bytes(4, &a.encode()));
        self.out
            .records
            .push(record(id::JS_METHOD_CALL, browser, body));
        self.out.log.push(format!("call {name}"));
    }

    fn function(&mut self, c: Callback) -> Js {
        let handle = self.next_function;
        self.next_function += 1;
        self.callbacks.insert(handle, c);
        Js::Function(handle)
    }

    fn call_promise(&mut self, name: &str, args: &[Js], resolve: Callback, reject: Callback) {
        let promise = Js::Object(vec![
            ("resolve".into(), self.function(resolve)),
            ("reject".into(), self.function(reject)),
        ]);
        let args: Vec<Js> = args.iter().cloned().chain([promise]).collect();
        self.call(name, &args);
    }

    pub fn receive(&mut self, r: &Record, handles: &mut BrowserHandles, now: Instant) -> Output {
        if let Some(h) = answer_basic(r, handles, &mut self.out.records) {
            self.out.log.push(format!("browser {h} created"));
            if self.main.is_none() {
                self.main = Some((h, now));
                self.status("Connected to Steam");
            }
        }
        let handled = match r.id {
            id::JS_REGISTER_METHOD => self.method_offered(r),
            id::JS_EXECUTE_CALLBACK => self.callback(r),
            _ => Some(()),
        };
        if handled.is_none() {
            self.out.log.push(format!(
                "message {} has an unexpected form ({} bytes)",
                r.id,
                r.body.len()
            ));
        }
        self.tick(now)
    }

    fn method_offered(&mut self, r: &Record) -> Option<()> {
        if self.main.is_some_and(|(h, _)| h == r.browser) {
            for (n, v) in fields(&r.body)? {
                if let (2, Field::Bytes(name)) = (n, v) {
                    self.offered.insert(text(name));
                }
            }
        }
        Some(())
    }

    pub fn tick(&mut self, now: Instant) -> Output {
        if let (false, Some((_, created))) = (self.started, self.main) {
            let missing: Vec<&str> = REGISTRATIONS
                .iter()
                .map(|r| r.0)
                .filter(|n| !self.offered.contains(*n))
                .collect();
            if missing.is_empty() || now.duration_since(created) > REGISTRATION_WAIT {
                self.started = true;
                if !missing.is_empty() {
                    self.out.log.push(format!(
                        "calling methods Steam has not offered: {missing:?}"
                    ));
                }
                self.status("Waiting for sign-in");
                for (name, callback) in REGISTRATIONS {
                    let f = self.function(callback);
                    self.call(name, &[f]);
                }
                for (channel, callback) in [
                    ("JumpList", Callback::TrayMessage),
                    ("PostToSteamUI", Callback::WindowMessage),
                ] {
                    let f = self.function(callback);
                    self.call("Messaging.RegisterForMessages", &[Js::str(channel), f]);
                }
                self.call("UI.NotifyLoginWindowShown", &[]);
            }
        }
        if self.login != LOADING_LIBRARY {
            self.loading_since = None;
        } else if now.duration_since(*self.loading_since.get_or_insert(now)) > LIBRARY_WAIT
            && !self.announced
        {
            self.out
                .log
                .push("Steam is still loading the library, continuing".to_owned());
            if self.can_skip {
                self.call("User.SkipWaitingForAppInfo", &[]);
            }
            self.announce();
        }
        self.time_launch(now);
        self.sign_in_to_friends(now);
        if let Some(since) = self.stopping {
            if self.running.is_empty() {
                self.out.log.push("the running games ended".to_owned());
                self.shut_down();
            } else if now.saturating_duration_since(since) > STOP_WAIT {
                self.stopping = None;
                self.out.log.push("a game did not stop".to_owned());
                self.status(format!(
                    "{} did not stop, so Steam stays open",
                    self.running_names()
                ));
            }
        }
        std::mem::take(&mut self.out)
    }

    fn sign_in_to_friends(&mut self, now: Instant) {
        if self.login != LOGGED_ON || self.friends_settled {
            return;
        }
        if let Some(asked) = self.friends_asked {
            if now.saturating_duration_since(asked) < FRIENDS_RETRY {
                return;
            }
            self.out
                .log
                .push("no answer about friends, asking again".to_owned());
        }
        self.friends_asked = Some(now);
        let what = "the friends setting";
        self.call_promise(
            "WebChat.GetSignIntoFriendsOnStart",
            &[],
            Callback::FriendsSetting,
            Callback::Rejected { what },
        );
    }

    fn announce(&mut self) {
        if !self.announced {
            self.announced = true;
            self.call("UI.NotifyAppInitialized", &[]);
            let args = [Js::str("main window"), Js::Bool(true), Js::Bool(false)];
            self.call_promise(
                "UI.NotifyStartupPainted",
                &args,
                Callback::Ignored,
                Callback::Ignored,
            );
            self.call_promise(
                "Apps.GetActiveGameActions",
                &[],
                Callback::ActiveActions,
                Callback::Ignored,
            );
        }
    }

    fn callback(&mut self, r: &Record) -> Option<()> {
        let (mut handle, mut args) = (0, Vec::new());
        for (n, v) in fields(&r.body)? {
            match (n, v) {
                (3, Field::Int(v)) => handle = v,
                (4, Field::Bytes(v)) => args.push(Js::decode(v)?),
                _ => {}
            }
        }
        let action = args.first().and_then(Js::as_int);
        let string = |i: usize| args.get(i).and_then(Js::as_str);
        let callback = self.callbacks.get(&handle)?.clone();
        if matches!(
            callback,
            Callback::LaunchOptions { .. }
                | Callback::Eulas { .. }
                | Callback::LoadFailed { .. }
                | Callback::ActiveActions
                | Callback::ActionDetails
                | Callback::FriendsSetting
                | Callback::FriendsConnection
                | Callback::Rejected { .. }
                | Callback::Ignored
        ) {
            self.callbacks.remove(&handle);
        }
        match callback {
            Callback::LoginState => {
                let state = args.get(1)?.as_int()?;
                let before = std::mem::replace(&mut self.login, state);
                self.can_skip = args.get(6) == Some(&Js::Bool(true));
                self.out.log.push(format!(
                    "login state {state}, can skip loading: {}",
                    self.can_skip
                ));
                match state {
                    NOT_STARTED => self.call("User.StartLogin", &[]),
                    NEEDS_LOGIN => self.status("Steam needs you to sign in. Sign in once with the original steamwebhelper.exe"),
                    WAITING_FOR_NETWORK => self.status("Waiting for the network"),
                    WAITING_FOR_SERVER => self.status("Signing in"),
                    LOADING_LIBRARY => self.status("Loading the library"),
                    LOGGED_ON => {
                        if self.launch.is_some() {
                            self.show_launch();
                        } else if before != LOGGED_ON {
                            self.status("Signed in");
                        }
                        self.announce();
                    }
                    SHUTTING_DOWN => self.status("Closing Steam"),
                    _ => {}
                }
            }
            Callback::Ignored => {}
            Callback::ActiveActions => {
                for a in args.first()?.items() {
                    let field = |name| a.get(name).and_then(Js::as_str).unwrap_or("");
                    if let (None, "LaunchApp", Some(id)) = (
                        &self.launch,
                        field("strActionName"),
                        a.get("nGameActionID").and_then(Js::as_int),
                    ) {
                        self.out
                            .log
                            .push("a launch was already in progress".to_owned());
                        self.launch_step(
                            id,
                            field("gameid"),
                            field("strTaskName"),
                            field("strTaskDetails"),
                        );
                    }
                }
            }
            Callback::ActionDetails => {
                let number = |name| match args.first()?.get(name)? {
                    Js::Str(s) => s.parse::<i64>().ok(),
                    v => v.as_int(),
                };
                let (id, done, total) = (
                    number("nGameActionID"),
                    number("strNumDone").unwrap_or(0),
                    number("strNumTotal").unwrap_or(0),
                );
                if let Some(l) = self
                    .launch
                    .as_mut()
                    .filter(|l| id.is_none_or(|i| i == l.action))
                {
                    l.percent = (total > 0 && (0..=total).contains(&done))
                        .then_some((done as f64 * 100.0 / total as f64) as i64);
                }
            }
            Callback::Rejected { what } => {
                self.out.log.push(format!("Steam rejected {what}"));
            }
            Callback::FriendsSetting => {
                if self.friends_settled {
                    return Some(());
                }
                if args.first() == Some(&Js::Bool(true)) {
                    self.call_promise(
                        "SharedConnection.AllocateSharedConnection",
                        &[],
                        Callback::FriendsConnection,
                        Callback::Rejected {
                            what: "the friends connection",
                        },
                    );
                } else {
                    self.friends_settled = true;
                    self.out
                        .log
                        .push("signing in to friends is turned off".to_owned());
                }
            }
            Callback::FriendsConnection => {
                let connection = action? as i32;
                if std::mem::replace(&mut self.friends_settled, true) {
                    return Some(());
                }
                let f = self.function(Callback::FriendsLogon { connection });
                self.call(
                    "SharedConnection.RegisterOnLogonInfoChanged",
                    &[Js::Int(connection), f],
                );
            }
            Callback::FriendsLogon { connection } => {
                let online = args.first()?.get("bLoggedOn") == Some(&Js::Bool(true));
                self.out
                    .log
                    .push(format!("friends connection online: {online}"));
                if online && !self.friends_online {
                    self.call(
                        "SharedConnection.SendMsg",
                        &[Js::Int(connection), Js::Str(base64(&online_status()))],
                    );
                    self.call_promise(
                        "SharedConnection.SendMsgAndAwaitBinaryResponse",
                        &[Js::Int(connection), Js::Str(base64(&persona_request()))],
                        Callback::Ignored,
                        Callback::Rejected {
                            what: "the request for friends' states",
                        },
                    );
                }
                self.friends_online = online;
            }
            Callback::Overview => {
                let Js::Bytes(b) = args.first()? else {
                    return None;
                };
                self.overview(b)?;
            }
            Callback::ActionStart => {
                self.launch_step(action?, string(1)?, "", "");
            }
            Callback::TaskChange => {
                let (gameid, task) = (string(1)?, string(3)?.to_owned());
                self.out.log.push(format!("launch task {task}"));
                match task.as_str() {
                    "Completed" => {
                        self.end_launch(action?);
                        let name = self.game_name(gameid);
                        self.status(format!("{name} is running"));
                        self.status_shows_running = true;
                    }
                    "Failed" => drop(self.end_launch(action?)),
                    _ => self.launch_step(action?, gameid, &task, string(4).unwrap_or("")),
                }
            }
            Callback::UserRequest => {
                let (game, request, details) = (string(1)?, string(3)?, string(4).unwrap_or(""));
                self.request(action?, game, request, details);
            }
            Callback::ShowError => {
                let (name, error) = (self.game_name(string(1)?), string(3)?.to_owned());
                self.out.log.push(format!("launch error {error}"));
                self.end_launch(action?);
                let number = error
                    .strip_prefix("AppError_")
                    .and_then(|n| n.parse::<usize>().ok());
                self.status(match number {
                    Some(APP_RUNNING) => {
                        format!("{name} is already running. Close it before launching it again")
                    }
                    Some(n) if n < APP_ERRORS.len() => {
                        format!("{name} did not start: {}", APP_ERRORS[n])
                    }
                    _ => format!("{name} did not start: {}", spaced(&error)),
                });
                self.status_shows_running = number == Some(APP_RUNNING);
            }
            Callback::ActionEnd => {
                let action = action?;
                self.waiting.remove(&action);
                if let Some(l) = self.end_launch(action) {
                    let name = self.game_name(&l.gameid);
                    self.status(format!("{name} was not started"));
                }
            }
            Callback::ShutdownState => {
                let (state, appid) = (action?, args.get(1)?.as_int()?);
                let force = args.get(2) == Some(&Js::Bool(true));
                if self.shutdown.replace((state, appid, force)) == Some((state, appid, force)) {
                    return Some(());
                }
                self.out
                    .log
                    .push(format!("shutdown state {state}, can force: {force}"));
                self.out.events.push(Event::CanForceExit(force));
                let name = self.game_name(&appid.to_string());
                match state {
                    0 => {}
                    2 | 6 => self.status(format!("Waiting for {name} to close")),
                    3 => self.status("Finishing cloud sync"),
                    4 => self.status("Finishing downloads"),
                    5 => self.status(format!("Stopping the download of {name}")),
                    8 => self.status("Waiting for a hardware update"),
                    10 => self.status("Logging off"),
                    _ => self.status("Closing Steam"),
                }
            }
            Callback::ShutdownFailed => {
                let (appid, ok) = (args.get(1)?.as_int()?, args.get(2) == Some(&Js::Bool(true)));
                self.out.log.push(format!("shutdown failed: {}", !ok));
                self.shutdown = None;
                if !ok {
                    self.out.events.push(Event::CanForceExit(false));
                    let name = self.game_name(&appid.to_string());
                    self.status(format!("Steam did not close. Close {name} first"));
                }
            }
            Callback::TrayMessage => {
                if string(1)? == "Open" {
                    self.out.log.push("tray menu".to_owned());
                    self.out.events.push(Event::TrayMenu);
                    let args = [Js::str("Jumplist"), Js::str("Rendered"), Js::str("")];
                    self.call_promise(
                        "Messaging.PostMessage",
                        &args,
                        Callback::Ignored,
                        Callback::Ignored,
                    );
                }
            }
            Callback::WindowMessage => {
                if string(1)? == "show-main-window" {
                    self.out.events.push(Event::ShowWindow);
                }
            }
            Callback::LaunchOptions { action, appid } => {
                let choices = args.first()?.items().iter().filter_map(|o| {
                    let index = o.get("nIndex")?.as_int()?;
                    let label = [o.get("strDescription"), o.get("strGameName")]
                        .into_iter()
                        .flatten()
                        .filter_map(Js::as_str)
                        .find(|s| !s.is_empty());
                    Some((
                        label.map_or_else(|| format!("Option {index}"), str::to_owned),
                        index.to_string(),
                    ))
                });
                let choices = choices.collect();
                self.ask(
                    action,
                    appid,
                    "Choose how to start the game",
                    choices,
                    Vec::new(),
                );
            }
            Callback::Eulas { action, appid } => {
                let mut eulas = Vec::new();
                for e in args.first()?.items() {
                    let url = e.get("url")?.as_str()?.replacen("http://", "https://", 1);
                    eulas.push(Eula {
                        id: e.get("id")?.clone(),
                        version: e.get("version")?.clone(),
                        url,
                    });
                }
                self.ask(
                    action,
                    appid,
                    "This game has a license agreement. Read it, then choose",
                    vec![("I accept".into(), "ShowEula".into())],
                    eulas,
                );
            }
            Callback::LoadFailed { action, what } => {
                self.status(format!(
                    "Steam could not load {what}, so the launch was cancelled"
                ));
                self.cancel(action);
            }
        }
        Some(())
    }

    fn overview(&mut self, b: &[u8]) -> Option<()> {
        let mut full = false;
        let (mut changed, mut removed) = (Vec::new(), Vec::new());
        for (n, v) in fields(b)? {
            match (n, v) {
                (1, Field::Bytes(v)) => changed.push(parse_app(v)?),
                (2, v) => push_u32s(&v, &mut removed)?,
                (3, Field::Int(v)) => full = v != 0,
                _ => {}
            }
        }
        let before = self.running.clone();
        if full {
            self.apps.clear();
            self.running.clear();
        }
        for entry in changed {
            let Entry {
                app,
                listed,
                running,
            } = entry;
            let appid = app.appid;
            for (keep, map) in [(listed, &mut self.apps), (running, &mut self.running)] {
                if keep {
                    map.insert(appid, app.clone());
                } else {
                    map.remove(&appid);
                }
            }
        }
        for appid in removed {
            self.running.remove(&appid);
            self.apps.remove(&appid);
        }
        let ended = before
            .into_iter()
            .find(|(appid, _)| !self.running.contains_key(appid));
        if let (true, Some((_, app))) = (self.status_shows_running, ended) {
            let names = self.running_names();
            self.status(match self.running.len() {
                0 => format!("{} closed", app.name),
                1 => format!("{names} is running"),
                _ => format!("{names} are running"),
            });
            self.status_shows_running = !self.running.is_empty();
        }
        let mut games: Vec<App> = self.apps.values().cloned().collect();
        games.sort_by_cached_key(|a| a.name.to_lowercase());
        self.out.log.push(format!(
            "{} games, {} installed, {} running",
            games.len(),
            games.iter().filter(|g| g.installed).count(),
            self.running.len()
        ));
        self.out.events.push(Event::Games(games));
        Some(())
    }

    fn game_name(&self, gameid: &str) -> String {
        let appid = appid_of(gameid);
        self.apps
            .get(&appid)
            .map_or_else(|| format!("app {appid}"), |a| a.name.clone())
    }

    fn request(&mut self, action: i64, gameid: &str, request: &str, details: &str) {
        let appid = appid_of(gameid);
        self.out.log.push(format!("launch request {request}"));
        self.waiting.insert(action, request.to_owned());
        let failed = |what| Callback::LoadFailed { action, what };
        let choice = |label: &str, reply: &str| (label.to_owned(), reply.to_owned());
        let (text, choices) = match (request, details) {
            ("CreatingProcess" | "ShowInterstitials", _) => return self.proceed(action, request),
            ("ProcessingShaderCache", _) => return,
            ("ShowLaunchOption", _) => {
                return self.call_promise(
                    "Apps.GetLaunchOptionsForApp",
                    &[Js::Int(appid as i32)],
                    Callback::LaunchOptions { action, appid },
                    failed("the launch options"),
                );
            }
            ("ShowEula", _) => {
                return self.call_promise(
                    "Apps.LoadEula",
                    &[Js::Int(appid as i32)],
                    Callback::Eulas { action, appid },
                    failed("the license agreement"),
                );
            }
            ("KickingOtherSession", _) => (
                "Your account is playing on another computer. Continuing ends that session",
                vec![choice("Play here", "KickOtherSession")],
            ),
            ("SynchronizingCloud" | "SynchronizingControllerConfig", "cloudconflict") => (
                "Your local and cloud saves differ. The save you do not keep is overwritten",
                vec![
                    choice("Keep the local save", "KeepLocal"),
                    choice("Keep the cloud save", "KeepRemote"),
                    choice("Start without syncing", "IgnoreCloud"),
                ],
            ),
            ("SynchronizingCloud" | "SynchronizingControllerConfig", "syncfailed") => (
                "Steam could not sync your saves",
                vec![choice("Start anyway", "IgnoreCloud")],
            ),
            ("SynchronizingCloud" | "SynchronizingControllerConfig", "pendingcloudsessions") => (
                "Another computer has saves that are not uploaded yet",
                vec![choice("Start anyway", "IgnorePendingCloudSessions")],
            ),
            ("RunningInstallScript", _) => (
                "The game's install script failed",
                vec![choice("Start anyway", "IgnoreInstallError")],
            ),
            ("ShowVROculusOnly", _) => (
                "This game is made for another VR system",
                vec![choice("Start anyway", "1")],
            ),
            ("ShowDurationControl", _) => (
                "Steam reports a play time limit for this game",
                vec![choice("Continue", "")],
            ),
            ("ShowCDKey", _) => (
                "This game has a product key. You can see it in the original Steam interface",
                vec![choice("Continue", "")],
            ),
            ("ShowGameArgs", _) => {
                let text =
                    format!("The game is being started with these extra arguments:\n\n{details}");
                return self.ask(
                    action,
                    appid,
                    &text,
                    vec![choice("Continue", request)],
                    Vec::new(),
                );
            }
            _ => {
                let text = format!("Steam is asking about: {}", spaced(request));
                return self.ask(
                    action,
                    appid,
                    &text,
                    vec![choice("Continue", request)],
                    Vec::new(),
                );
            }
        };
        self.ask(action, appid, text, choices, Vec::new());
    }

    fn ask(
        &mut self,
        action: i64,
        appid: u32,
        text: &str,
        choices: Vec<(String, String)>,
        eulas: Vec<Eula>,
    ) {
        if self.waiting.contains_key(&action) {
            let game = self.game_name(&appid.to_string());
            self.out.events.push(Event::Prompt(Prompt {
                action,
                appid,
                game,
                text: text.to_owned(),
                choices,
                eulas,
            }));
        }
    }

    fn exit(&mut self) {
        if self.running.is_empty() {
            return self.shut_down();
        }
        let game = self.running_names();
        let text = "This is still running, and Steam does not close it when it exits.\n\nStopping it loses anything you have not saved".to_owned();
        let choices = vec![
            ("Stop it and exit Steam".to_owned(), STOP_GAME.to_owned()),
            (
                "Exit Steam and leave it running".to_owned(),
                LEAVE_GAME.to_owned(),
            ),
        ];
        self.out.events.push(Event::Prompt(Prompt {
            action: EXIT_ACTION,
            appid: 0,
            game,
            text,
            choices,
            eulas: Vec::new(),
        }));
    }

    fn shut_down(&mut self) {
        self.stopping = None;
        self.launch = None;
        self.status("Closing Steam");
        self.call("User.StartShutdown", &[Js::Bool(true)]);
    }

    fn running_names(&self) -> String {
        self.running
            .values()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn proceed(&mut self, action: i64, reply: &str) {
        self.waiting.remove(&action);
        self.call(
            "Apps.ContinueGameAction",
            &[Js::Int(action as i32), Js::str(reply)],
        );
    }

    fn cancel(&mut self, action: i64) {
        self.waiting.remove(&action);
        self.call("Apps.CancelGameAction", &[Js::Int(action as i32)]);
    }

    pub fn command(&mut self, c: Command) -> Output {
        match c {
            _ if self.main.is_none() => self.status("Not connected to Steam yet"),
            Command::Launch(gameid) => self.call(
                "Apps.RunGame",
                &[
                    Js::Str(gameid),
                    Js::str(""),
                    Js::Int(-1),
                    Js::Int(LAUNCH_SOURCE),
                ],
            ),
            Command::Answer {
                prompt:
                    Prompt {
                        action: EXIT_ACTION,
                        ..
                    },
                reply,
            } => match reply.as_deref() {
                Some(STOP_GAME) => {
                    self.status(format!("Stopping {}", self.running_names()));
                    let ids: Vec<String> =
                        self.running.values().map(|a| a.gameid.clone()).collect();
                    for id in ids {
                        self.call("Apps.TerminateApp", &[Js::Str(id), Js::Bool(false)]);
                    }
                    self.stopping = Some(Instant::now());
                }
                Some(_) => self.shut_down(),
                None => self.status("Exit cancelled"),
            },
            Command::Answer { prompt, .. } if !self.waiting.contains_key(&prompt.action) => {
                self.status("That launch has already ended")
            }
            Command::Answer {
                prompt,
                reply: None,
            } => {
                self.cancel(prompt.action);
                self.status("Launch cancelled");
            }
            Command::Answer {
                prompt,
                reply: Some(reply),
            } => {
                for e in prompt.eulas {
                    self.call(
                        "Apps.MarkEulaAccepted",
                        &[Js::Int(prompt.appid as i32), e.id, e.version],
                    );
                }
                self.proceed(prompt.action, &reply);
            }
            Command::ExitSteam => {
                self.stopping = None;
                self.exit();
            }
            Command::ForceExit => {
                self.status("Closing Steam now");
                self.call("User.ForceShutdown", &[]);
            }
        }
        std::mem::take(&mut self.out)
    }
}

fn steam_message(kind: u32, header: Message, body: Message) -> Vec<u8> {
    const PROTOBUF: u32 = 1 << 31;
    let mut message = (kind | PROTOBUF).to_le_bytes().to_vec();
    message.extend((header.0.len() as u32).to_le_bytes());
    message.extend(header.0);
    message.extend(body.0);
    message
}

fn persona_request() -> Vec<u8> {
    const SERVICE_METHOD: u32 = 151;
    let header = Message::default().bytes(12, b"Chat.RequestFriendPersonaStates#1");
    steam_message(SERVICE_METHOD, header, Message::default())
}

fn online_status() -> Vec<u8> {
    const CLIENT_CHANGE_STATUS: u32 = 716;
    const ONLINE: u64 = 1;
    let body = Message::default()
        .int(1, ONLINE)
        .int(5, 0)
        .int(7, 1)
        .int(8, 0);
    steam_message(CLIENT_CHANGE_STATUS, Message::default(), body)
}

fn appid_of(gameid: &str) -> u32 {
    gameid
        .parse::<u64>()
        .map_or(0, |id| (id & 0xff_ffff) as u32)
}

fn spaced(s: &str) -> String {
    let mut out = String::new();
    let mut last_lower = false;
    for c in s.chars() {
        if c.is_uppercase() && last_lower {
            out.push(' ');
        }
        last_lower = c.is_lowercase();
        out.extend(c.to_lowercase());
    }
    out
}

struct Entry {
    app: App,
    listed: bool,
    running: bool,
}

fn parse_app(b: &[u8]) -> Option<Entry> {
    let (mut appid, mut name, mut gameid) = (0, String::new(), String::new());
    let (mut visible, mut owned, mut kind, mut installed, mut running) =
        (false, false, 0, false, false);
    for (n, v) in fields(b)? {
        match (n, v) {
            (1, Field::Int(v)) => appid = v as u32,
            (2, Field::Bytes(v)) => name = text(v),
            (4, Field::Int(v)) => visible = v != 0,
            (5, Field::Int(v)) => owned = v != 0,
            (7, Field::Int(v)) => kind = v,
            (41, Field::Bytes(v)) => gameid = text(v),
            (43, Field::Bytes(v)) => {
                let (mut client, mut status, mut present) = (0, 0, false);
                for (n, v) in fields(v)? {
                    match (n, v) {
                        (1, Field::Int(v)) => client = v,
                        (3, Field::Int(v)) => status = v,
                        (6, Field::Int(v)) => present = v != 0,
                        _ => {}
                    }
                }
                installed |= client == 0 && present;
                running |= client == 0 && RUNNING.contains(&status);
            }
            _ => {}
        }
    }
    if gameid.is_empty() {
        gameid = appid.to_string();
    }
    let listed = visible && owned && matches!(kind, APP_TYPE_GAME | APP_TYPE_APPLICATION);
    Some(Entry {
        app: App {
            appid,
            name,
            gameid,
            installed,
        },
        listed,
        running,
    })
}
