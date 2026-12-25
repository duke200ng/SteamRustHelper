use crate::{
    dialog::{choose, show_error_over, show_info, Button, Hwnd, TITLE},
    ui::{
        create_window, layout_font, run_messages, set_text, text_of, Rect, BS_DEFPUSHBUTTON,
        ES_AUTOHSCROLL, WS_BORDER, WS_TABSTOP,
    },
};
use minimal_webhelper::{
    setup::{self, Places},
    steam::{wide, Steam, PROGRAM},
};
use std::{
    cell::RefCell,
    ffi::c_void,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    ptr,
    thread::sleep,
    time::Duration,
};

#[repr(C)]
struct OpenFileName {
    size: u32,
    owner: Hwnd,
    instance: *mut c_void,
    filter: *const u16,
    custom_filter: *mut u16,
    custom_filter_len: u32,
    filter_index: u32,
    file: *mut u16,
    file_len: u32,
    title_out: *mut u16,
    title_out_len: u32,
    folder: *const u16,
    title: *const u16,
    flags: u32,
    offsets: u32,
    extension: *const u16,
    data: isize,
    hook: *const c_void,
    template: *const u16,
    reserved: *const c_void,
    reserved2: u32,
    flags_ex: u32,
}

#[link(name = "comdlg32")]
extern "system" {
    fn GetOpenFileNameW(o: *mut OpenFileName) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn DefWindowProcW(h: Hwnd, m: u32, w: usize, l: isize) -> isize;
    fn GetDlgItem(h: Hwnd, id: i32) -> Hwnd;
    fn PostQuitMessage(code: i32);
    fn GetClientRect(h: Hwnd, r: *mut Rect) -> i32;
    fn SetWindowPos(h: Hwnd, after: Hwnd, x: i32, y: i32, w: i32, height: i32, flags: u32) -> i32;
}

const INSTALL: usize = 1;
const CANCEL: usize = 2;
const PATH: usize = 100;
const BROWSE: usize = 101;
const LABEL: usize = 102;

thread_local! {
    static SETUP: RefCell<PathBuf> = const { RefCell::new(PathBuf::new()) };
    static FONT: RefCell<usize> = const { RefCell::new(0) };
}

fn layout(h: Hwnd, new_dpi: bool) {
    let ids = [LABEL, PATH, BROWSE, INSTALL, CANCEL];
    let controls: Vec<Hwnd> = ids
        .iter()
        .map(|id| unsafe { GetDlgItem(h, *id as i32) })
        .collect();
    let dpi = FONT.with_borrow_mut(|f| layout_font(h, &controls, f, new_dpi));
    let px = |v: i32| v * dpi / 96;
    let mut r = Rect::default();
    unsafe { GetClientRect(h, &mut r) };
    let (pad, row, button) = (px(14), px(28), px(100));
    let (right, bottom) = (r.right - pad, r.bottom - pad - row);
    for (control, (x, y, w)) in controls.iter().zip([
        (pad, pad, right - pad),
        (pad, px(76), right - 2 * pad - button + px(4)),
        (right - button, px(76), button),
        (right - 2 * button - px(10), bottom, button),
        (right - button, bottom, button),
    ]) {
        let height = if *control == controls[0] { px(56) } else { row };
        unsafe { SetWindowPos(*control, ptr::null_mut(), x, y, w, height, 0x14) };
    }
}

fn browse(h: Hwnd, path: Hwnd) {
    let mut file = [0u16; 1024];
    let filter: Vec<u16> = "steamwebhelper.exe\0steamwebhelper.exe\0\0"
        .encode_utf16()
        .collect();
    let title = wide("Find Steam's steamwebhelper.exe");
    let folder = setup::find(&text_of(path))
        .ok()
        .map(|s| wide(&s.live().parent().unwrap_or(Path::new("")).to_string_lossy()));
    let mut o: OpenFileName = unsafe { std::mem::zeroed() };
    o.size = size_of::<OpenFileName>() as u32;
    o.owner = h;
    o.filter = filter.as_ptr();
    o.file = file.as_mut_ptr();
    o.file_len = file.len() as u32;
    o.folder = folder.as_ref().map_or(ptr::null(), |f| f.as_ptr());
    o.title = title.as_ptr();
    o.flags = 0x1000 | 0x800 | 0x4 | 0x8;
    if unsafe { GetOpenFileNameW(&mut o) } != 0 {
        let len = file.iter().position(|c| *c == 0).unwrap_or(0);
        set_text(path, &String::from_utf16_lossy(&file[..len]));
    }
}

fn install(h: Hwnd, path: Hwnd) {
    let me = SETUP.with_borrow(Clone::clone);
    let done = setup::find(&text_of(path))
        .and_then(|s| setup::install(&s, &me, &Places::standard()).map(|()| s));
    let steam = match done {
        Ok(s) => s,
        Err(e) => return show_error_over(h, &e),
    };
    let text = "Its shortcut is on the desktop and in the Start menu. Your normal Steam shortcut still opens the normal Steam";
    let open = Button {
        id: 1000,
        text: "Open SteamRustHelper",
        enabled: true,
    };
    let finish = Button {
        id: 1001,
        text: "Finish",
        enabled: true,
    };
    if let Ok(Some(1000)) = choose(
        h,
        TITLE,
        "SteamRustHelper is installed",
        text,
        &[open, finish],
    ) {
        if let Err(e) = Command::new(steam.program()).spawn() {
            show_error_over(h, &format!("SteamRustHelper could not be opened: {e}"));
        }
    }
    unsafe { PostQuitMessage(0) };
}

unsafe extern "system" fn window_proc(h: Hwnd, m: u32, w: usize, l: isize) -> isize {
    match (m, w & 0xffff) {
        (0x111, INSTALL) => install(h, GetDlgItem(h, PATH as i32)),
        (0x111, BROWSE) => browse(h, GetDlgItem(h, PATH as i32)),
        (0x111, CANCEL) | (0x10, _) => PostQuitMessage(0),
        (0x5, _) => layout(h, false),
        (0x2e0, _) => {
            let r = *(l as *const Rect);
            SetWindowPos(
                h,
                ptr::null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                0x14,
            );
            layout(h, true);
        }
        _ => return DefWindowProcW(h, m, w, l),
    }
    0
}

pub fn run(me: &Path) -> io::Result<()> {
    SETUP.set(me.into());
    let path = setup::suggestion();
    let label = "SteamRustHelper is a small games list that can replace Steam's own interface.\nSteam's files stay as they are, except while you use it. Where is steamwebhelper.exe?";
    let controls = [
        (LABEL, "STATIC", label, 0x80),
        (
            PATH,
            "EDIT",
            path.as_str(),
            WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL,
        ),
        (BROWSE, "BUTTON", "Browse...", WS_TABSTOP),
        (INSTALL, "BUTTON", "Install", WS_TABSTOP | BS_DEFPUSHBUTTON),
        (CANCEL, "BUTTON", "Cancel", WS_TABSTOP),
    ];
    let (window, handles) = create_window(
        "SteamRustHelperSetup",
        "Install SteamRustHelper",
        window_proc,
        0xca_0000,
        (620, 210),
        &controls,
    )?;
    layout(window, true);
    crate::ui::show(window, handles[3]);
    run_messages(window);
    Ok(())
}

pub fn uninstall(steam: &Steam) -> io::Result<()> {
    let remove = Button {
        id: 1000,
        text: "Remove SteamRustHelper",
        enabled: true,
    };
    if choose(
        ptr::null_mut(),
        TITLE,
        "Remove SteamRustHelper?",
        "Steam and your games stay installed",
        &[remove],
    )?
    .is_some()
    {
        setup::uninstall(steam, &Places::standard()).map_err(io::Error::other)?;
        let program = steam.program();
        Command::new(setup::removal_copy()?)
            .arg("/remove")
            .arg(program.parent().unwrap_or(&program))
            .spawn()?;
    }
    Ok(())
}

pub fn remove_program(folder: &Path) -> io::Result<()> {
    let program = folder.join(PROGRAM);
    for _ in 0..50 {
        if fs::remove_file(&program).is_ok() || !program.exists() {
            show_info("SteamRustHelper was removed");
            return Ok(());
        }
        sleep(Duration::from_millis(100));
    }
    Err(io::Error::other(format!(
        "{} is still in use. Delete it yourself",
        program.display()
    )))
}
