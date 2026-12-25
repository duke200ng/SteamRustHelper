use crate::dialog::{choose, icon, show_error, Button, Hwnd};
use minimal_webhelper::{
    session::{App, Command, Event, Prompt},
    steam::wide,
};
use std::{
    cell::RefCell,
    ffi::c_void,
    io, ptr,
    sync::mpsc::{channel, Receiver, Sender as Channel},
};

pub type WndProc = unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize;

#[repr(C)]
struct WndClass {
    style: u32,
    proc: WndProc,
    cls_extra: i32,
    wnd_extra: i32,
    instance: *mut c_void,
    icon: *mut c_void,
    cursor: *mut c_void,
    background: *mut c_void,
    menu: *const u16,
    name: *const u16,
}

#[repr(C)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(c: *const WndClass) -> u16;
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        text: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: Hwnd,
        menu: usize,
        instance: *mut c_void,
        param: *const c_void,
    ) -> Hwnd;
    fn DefWindowProcW(h: Hwnd, m: u32, w: usize, l: isize) -> isize;
    fn GetMessageW(m: *mut Msg, h: Hwnd, min: u32, max: u32) -> i32;
    fn IsDialogMessageW(h: Hwnd, m: *mut Msg) -> i32;
    fn TranslateMessage(m: *const Msg) -> i32;
    fn DispatchMessageW(m: *const Msg) -> isize;
    fn PostMessageW(h: Hwnd, m: u32, w: usize, l: isize) -> i32;
    fn SendMessageW(h: Hwnd, m: u32, w: usize, l: isize) -> isize;
    fn GetClientRect(h: Hwnd, r: *mut Rect) -> i32;
    fn SetWindowPos(h: Hwnd, after: Hwnd, x: i32, y: i32, w: i32, height: i32, flags: u32) -> i32;
    fn ShowWindow(h: Hwnd, cmd: i32) -> i32;
    fn SetForegroundWindow(h: Hwnd) -> i32;
    fn SetFocus(h: Hwnd) -> Hwnd;
    fn EnableWindow(h: Hwnd, on: i32) -> i32;
    fn SetWindowTextW(h: Hwnd, t: *const u16) -> i32;
    fn GetWindowTextW(h: Hwnd, t: *mut u16, n: i32) -> i32;
    fn GetDpiForWindow(h: Hwnd) -> u32;
    fn LoadCursorW(i: *mut c_void, name: usize) -> *mut c_void;
    fn CreatePopupMenu() -> *mut c_void;
    fn AppendMenuW(menu: *mut c_void, flags: u32, id: usize, text: *const u16) -> i32;
    fn TrackPopupMenu(
        menu: *mut c_void,
        flags: u32,
        x: i32,
        y: i32,
        reserved: i32,
        h: Hwnd,
        r: *const Rect,
    ) -> i32;
    fn DestroyMenu(menu: *mut c_void) -> i32;
    fn GetCursorPos(p: *mut [i32; 2]) -> i32;
    fn IsIconic(h: Hwnd) -> i32;
}
#[link(name = "gdi32")]
extern "system" {
    fn CreateFontW(
        h: i32,
        w: i32,
        esc: i32,
        orient: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike: u32,
        charset: u32,
        out: u32,
        clip: u32,
        quality: u32,
        pitch: u32,
        face: *const u16,
    ) -> *mut c_void;
    fn DeleteObject(o: *mut c_void) -> i32;
}
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        h: Hwnd,
        verb: *const u16,
        file: *const u16,
        args: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
}

const WM_SIZE: u32 = 0x5;
const WM_SETFONT: u32 = 0x30;
const WM_CLOSE: u32 = 0x10;
const WM_COMMAND: u32 = 0x111;
const WM_SETREDRAW: u32 = 0xb;
const WM_DPICHANGED: u32 = 0x2e0;
const WM_APP: u32 = 0x8000;
const EM_SETCUEBANNER: u32 = 0x1501;
const LB_ADDSTRING: u32 = 0x180;
const LB_RESETCONTENT: u32 = 0x184;
const LB_SETCURSEL: u32 = 0x186;
const LB_GETCURSEL: u32 = 0x188;
const LB_SETTOPINDEX: u32 = 0x197;
const BM_GETCHECK: u32 = 0xf0;
const BM_SETCHECK: u32 = 0xf1;
const EN_CHANGE: usize = 0x300;
const LBN_SELCHANGE: usize = 1;
const LBN_DBLCLK: usize = 2;

const WS_CHILD_VISIBLE: u32 = 0x5000_0000;
pub const WS_TABSTOP: u32 = 0x1_0000;
pub const WS_BORDER: u32 = 0x80_0000;
const WS_VSCROLL: u32 = 0x20_0000;
const WS_CLIPCHILDREN: u32 = 0x200_0000;
const WS_OVERLAPPEDWINDOW: u32 = 0xcf_0000;
pub const ES_AUTOHSCROLL: u32 = 0x80;
const LBS_NOTIFY_NOINTEGRALHEIGHT: u32 = 0x101;
pub const BS_DEFPUSHBUTTON: u32 = 1;
const BS_AUTOCHECKBOX: u32 = 3;
const SS_ENDELLIPSIS_NOPREFIX: u32 = 0x4080;

const SW_SHOWNORMAL: i32 = 1;
const SW_HIDE: i32 = 0;
const SW_SHOW: i32 = 5;
const SW_MINIMIZE: i32 = 6;
const SW_RESTORE: i32 = 9;
const SWP_NOZORDER_NOACTIVATE: u32 = 0x14;
const SWP_NOMOVE: u32 = 0x2;

const LAUNCH: usize = 1;
const SEARCH: usize = 100;
const LIST: usize = 101;
const INSTALLED: usize = 102;
const EXIT: usize = 103;
const STATUS: usize = 104;

const SHOW: usize = 105;
const MF_SEPARATOR: u32 = 0x800;
const TPM_TRAY: u32 = 0x100 | 0x80 | 0x20 | 0x2;

struct State {
    controls: Vec<(usize, Hwnd)>,
    font: usize,
    games: Vec<App>,
    shown: Vec<usize>,
    can_force_exit: bool,
    events: Receiver<Event>,
    commands: Channel<Command>,
}

impl State {
    fn control(&self, id: usize) -> Hwnd {
        self.controls
            .iter()
            .find(|c| c.0 == id)
            .map_or(ptr::null_mut(), |c| c.1)
    }

    fn selected(&self) -> Option<&App> {
        let i = unsafe { SendMessageW(self.control(LIST), LB_GETCURSEL, 0, 0) };
        self.games.get(*self.shown.get(usize::try_from(i).ok()?)?)
    }

    fn fill(&mut self, keep_selection: bool) {
        let previous = self.selected().filter(|_| keep_selection).map(|a| a.appid);
        let mut buf = [0u16; 256];
        let list = self.control(LIST);
        unsafe {
            let n = GetWindowTextW(self.control(SEARCH), buf.as_mut_ptr(), buf.len() as i32);
            let query = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase();
            let installed_only = SendMessageW(self.control(INSTALLED), BM_GETCHECK, 0, 0) == 1;
            self.shown = (0..self.games.len())
                .filter(|i| {
                    let g = &self.games[*i];
                    (g.installed || !installed_only)
                        && query
                            .split_whitespace()
                            .all(|w| g.name.to_lowercase().contains(w))
                })
                .collect();
            SendMessageW(list, WM_SETREDRAW, 0, 0);
            SendMessageW(list, LB_RESETCONTENT, 0, 0);
            for i in &self.shown {
                let g = &self.games[*i];
                let text = if g.installed {
                    g.name.clone()
                } else {
                    format!("{}  (not installed)", g.name)
                };
                SendMessageW(list, LB_ADDSTRING, 0, wide(&text).as_ptr() as isize);
            }
            let row = self
                .shown
                .iter()
                .position(|i| Some(self.games[*i].appid) == previous)
                .unwrap_or(0);
            SendMessageW(list, LB_SETCURSEL, row, 0);
            if row == 0 {
                SendMessageW(list, LB_SETTOPINDEX, 0, 0);
            }
            SendMessageW(list, WM_SETREDRAW, 1, 0);
        }
        self.update_launch();
    }

    fn update_launch(&self) {
        let ready = self.selected().is_some_and(|a| a.installed);
        unsafe { EnableWindow(self.control(LAUNCH), i32::from(ready)) };
    }

    fn exit_label(&self) -> &'static str {
        if self.can_force_exit {
            "Exit now"
        } else {
            "Exit Steam"
        }
    }

    fn exit(&self) {
        drop(self.commands.send(if self.can_force_exit {
            Command::ForceExit
        } else {
            Command::ExitSteam
        }));
    }

    fn set_status(&self, s: &str) {
        unsafe { SetWindowTextW(self.control(STATUS), wide(s).as_ptr()) };
    }

    fn layout(&mut self, window: Hwnd, new_dpi: bool) {
        let mut r = Rect::default();
        unsafe { GetClientRect(window, &mut r) };
        let controls: Vec<Hwnd> = self.controls.iter().map(|c| c.1).collect();
        let dpi = layout_font(window, &controls, &mut self.font, new_dpi);
        let px = |v: i32| v * dpi / 96;
        let (pad, row, width, height) = (px(10), px(28), r.right, r.bottom);
        let (check, button) = (px(120), px(100));
        let bottom = height - pad - row;
        for (id, x, y, w, h) in [
            (SEARCH, pad, pad, width - 3 * pad - check, row),
            (INSTALLED, width - pad - check, pad, check, row),
            (
                LIST,
                pad,
                2 * pad + row,
                width - 2 * pad,
                bottom - 3 * pad - row,
            ),
            (
                STATUS,
                pad,
                bottom + px(5),
                width - 4 * pad - 2 * button,
                row - px(5),
            ),
            (EXIT, width - 2 * pad - 2 * button, bottom, button, row),
            (LAUNCH, width - pad - button, bottom, button, row),
        ] {
            unsafe {
                SetWindowPos(
                    self.control(id),
                    ptr::null_mut(),
                    x,
                    y,
                    w.max(0),
                    h.max(0),
                    SWP_NOZORDER_NOACTIVATE,
                )
            };
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

fn ask(window: Hwnd, p: &Prompt) -> Option<String> {
    const FIRST_CHOICE: i32 = 1000;
    let mut content = p.text.clone();
    for e in &p.eulas {
        content.push_str(&format!("\n\n{}", e.url));
    }
    let mut buttons: Vec<Button> = p
        .choices
        .iter()
        .zip(FIRST_CHOICE..)
        .map(|(c, id)| Button {
            id,
            text: &c.0,
            enabled: true,
        })
        .collect();
    let open = FIRST_CHOICE + buttons.len() as i32;
    let links: Vec<&str> = p
        .eulas
        .iter()
        .map(|e| e.url.as_str())
        .filter(|u| u.starts_with("https://"))
        .collect();
    if !links.is_empty() {
        buttons.insert(
            0,
            Button {
                id: open,
                text: "Open the agreement in your browser",
                enabled: true,
            },
        );
    }
    loop {
        match choose(window, "Steam", &p.game, &content, &buttons) {
            Ok(Some(id)) if id == open => {
                for url in &links {
                    unsafe {
                        ShellExecuteW(
                            window,
                            ptr::null(),
                            wide(url).as_ptr(),
                            ptr::null(),
                            ptr::null(),
                            SW_SHOWNORMAL,
                        )
                    };
                }
            }
            Ok(id) => {
                return p
                    .choices
                    .get(usize::try_from(id? - FIRST_CHOICE).ok()?)
                    .map(|c| c.1.clone())
            }
            Err(e) => {
                show_error(&format!(
                    "The question from Steam could not be shown ({e}). The launch is cancelled."
                ));
                return None;
            }
        }
    }
}

fn bring_to_front(window: Hwnd) {
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        } else {
            ShowWindow(window, SW_SHOW);
        }
        SetForegroundWindow(window);
    }
}

fn tray_menu(window: Hwnd) {
    let exit = with(|s| s.exit_label()).unwrap_or("Exit Steam");
    let chosen = unsafe {
        let mut at = [0; 2];
        GetCursorPos(&mut at);
        let menu = CreatePopupMenu();
        AppendMenuW(menu, 0, SHOW, wide("Show games").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        AppendMenuW(menu, 0, EXIT, wide(exit).as_ptr());
        SetForegroundWindow(window);
        let chosen = TrackPopupMenu(menu, TPM_TRAY, at[0], at[1], 0, window, ptr::null());
        DestroyMenu(menu);
        chosen as usize
    };
    match chosen {
        SHOW => bring_to_front(window),
        EXIT => drop(with(|s| s.exit())),
        _ => {}
    }
}

fn handle_events(window: Hwnd) {
    while let Some(Ok(event)) = with(|s| s.events.try_recv()) {
        match event {
            Event::Games(games) => drop(with(|s| {
                if s.games != games {
                    s.games = games;
                    s.fill(true);
                }
            })),
            Event::Status(text) => drop(with(|s| s.set_status(&text))),
            Event::TrayMenu => tray_menu(window),
            Event::ShowWindow => bring_to_front(window),
            Event::CanForceExit(can) => drop(with(|s| {
                s.can_force_exit = can;
                unsafe { SetWindowTextW(s.control(EXIT), wide(s.exit_label()).as_ptr()) };
            })),
            Event::Prompt(prompt) => {
                bring_to_front(window);
                let reply = ask(window, &prompt);
                with(|s| drop(s.commands.send(Command::Answer { prompt, reply })));
            }
        }
    }
}

fn on_command(id: usize, code: usize) {
    with(|s| match (id, code) {
        (SEARCH, EN_CHANGE) => s.fill(false),
        (INSTALLED, 0) => s.fill(true),
        (LIST, LBN_SELCHANGE) => s.update_launch(),
        (LAUNCH, 0) | (LIST, LBN_DBLCLK) => match s.selected() {
            Some(a) if a.installed => drop(s.commands.send(Command::Launch(a.gameid.clone()))),
            Some(a) => s.set_status(&format!("{} is not installed", a.name)),
            None => {}
        },
        (EXIT, 0) => s.exit(),
        _ => {}
    });
}

unsafe extern "system" fn window_proc(h: Hwnd, m: u32, w: usize, l: isize) -> isize {
    match m {
        WM_APP => handle_events(h),
        WM_COMMAND => on_command(w & 0xffff, w >> 16 & 0xffff),
        WM_SIZE => drop(with(|s| s.layout(h, false))),
        WM_DPICHANGED => {
            let r = *(l as *const Rect);
            SetWindowPos(
                h,
                ptr::null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER_NOACTIVATE,
            );
            with(|s| s.layout(h, true));
        }
        WM_CLOSE => {
            let tray_icon_exists = with(|s| !s.games.is_empty()).unwrap_or(false);
            ShowWindow(
                h,
                if tray_icon_exists {
                    SW_HIDE
                } else {
                    SW_MINIMIZE
                },
            );
        }
        _ => return DefWindowProcW(h, m, w, l),
    }
    0
}

type Label<'a> = (usize, &'a str, &'a str, u32);

pub fn create_window(
    class: &str,
    title: &str,
    proc: WndProc,
    style: u32,
    size: (i32, i32),
    labels: &[Label],
) -> io::Result<(Hwnd, Vec<Hwnd>)> {
    let class = wide(class);
    unsafe {
        let c = WndClass {
            style: 0,
            proc,
            cls_extra: 0,
            wnd_extra: 0,
            instance: ptr::null_mut(),
            icon: icon(),
            cursor: LoadCursorW(ptr::null_mut(), 32512),
            background: 16 as *mut c_void,
            menu: ptr::null(),
            name: class.as_ptr(),
        };
        if RegisterClassW(&c) == 0 {
            return Err(io::Error::last_os_error());
        }
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            wide(title).as_ptr(),
            style | WS_CLIPCHILDREN,
            i32::MIN,
            0,
            size.0,
            size.1,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null(),
        );
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        let px = |v: i32| v * GetDpiForWindow(window) as i32 / 96;
        SetWindowPos(
            window,
            ptr::null_mut(),
            0,
            0,
            px(size.0),
            px(size.1),
            SWP_NOZORDER_NOACTIVATE | SWP_NOMOVE,
        );
        let mut controls = Vec::new();
        for (id, class, text, style) in labels {
            let h = CreateWindowExW(
                0,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD_VISIBLE | style,
                0,
                0,
                0,
                0,
                window,
                *id,
                ptr::null_mut(),
                ptr::null(),
            );
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            controls.push(h);
        }
        Ok((window, controls))
    }
}

pub fn layout_font(window: Hwnd, controls: &[Hwnd], font: &mut usize, new_dpi: bool) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(window) as i32;
        if new_dpi {
            let new = CreateFontW(
                -14 * dpi / 96,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                wide("Segoe UI").as_ptr(),
            );
            for h in controls {
                SendMessageW(*h, WM_SETFONT, new as usize, 1);
            }
            DeleteObject(std::mem::replace(font, new as usize) as *mut c_void);
        }
        dpi
    }
}

pub fn show(window: Hwnd, focus: Hwnd) {
    unsafe {
        ShowWindow(window, SW_SHOWNORMAL);
        SetFocus(focus);
    }
}

pub fn run_messages(window: Hwnd) {
    unsafe {
        let mut m: Msg = std::mem::zeroed();
        while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(window, &mut m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}

pub fn text_of(control: Hwnd) -> String {
    let mut b = [0u16; 1024];
    let n = unsafe { GetWindowTextW(control, b.as_mut_ptr(), b.len() as i32) };
    String::from_utf16_lossy(&b[..n as usize])
}

pub fn set_text(control: Hwnd, text: &str) {
    unsafe { SetWindowTextW(control, wide(text).as_ptr()) };
}

pub struct Sender {
    window: usize,
    events: Channel<Event>,
}

impl Sender {
    pub fn send(&self, e: Event) {
        if self.events.send(e).is_ok() {
            unsafe { PostMessageW(self.window as Hwnd, WM_APP, 0, 0) };
        }
    }
}

pub struct Window(Hwnd);

impl Window {
    pub fn create() -> io::Result<(Window, Sender, Receiver<Command>)> {
        let (event_tx, events) = channel();
        let (commands, command_rx) = channel();
        unsafe {
            let labels = [
                (SEARCH, "EDIT", "", WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL),
                (
                    INSTALLED,
                    "BUTTON",
                    "Installed only",
                    WS_TABSTOP | BS_AUTOCHECKBOX,
                ),
                (
                    LIST,
                    "LISTBOX",
                    "",
                    WS_TABSTOP | WS_BORDER | WS_VSCROLL | LBS_NOTIFY_NOINTEGRALHEIGHT,
                ),
                (
                    STATUS,
                    "STATIC",
                    "Waiting for Steam",
                    SS_ENDELLIPSIS_NOPREFIX,
                ),
                (EXIT, "BUTTON", "Exit Steam", WS_TABSTOP),
                (LAUNCH, "BUTTON", "Launch", WS_TABSTOP | BS_DEFPUSHBUTTON),
            ];
            let (window, handles) = create_window(
                "MinimalSteamWebhelper",
                "Steam games",
                window_proc,
                WS_OVERLAPPEDWINDOW,
                (640, 720),
                &labels,
            )?;
            let controls = labels.iter().map(|l| l.0).zip(handles).collect();
            let mut state = State {
                controls,
                font: 0,
                games: Vec::new(),
                shown: Vec::new(),
                can_force_exit: false,
                events,
                commands,
            };
            SendMessageW(
                state.control(SEARCH),
                EM_SETCUEBANNER,
                1,
                wide("Search").as_ptr() as isize,
            );
            SendMessageW(state.control(INSTALLED), BM_SETCHECK, 1, 0);
            state.layout(window, true);
            state.update_launch();
            let search = state.control(SEARCH);
            STATE.with(|s| *s.borrow_mut() = Some(state));
            show(window, search);
            Ok((
                Window(window),
                Sender {
                    window: window as usize,
                    events: event_tx,
                },
                command_rx,
            ))
        }
    }

    pub fn run(&self) {
        run_messages(self.0);
    }
}
