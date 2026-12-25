use minimal_webhelper::steam::wide;
use std::{ffi::c_void, io, ptr};

pub type Hwnd = *mut c_void;

#[repr(C, packed)]
struct TaskButton {
    id: i32,
    text: *const u16,
}

#[repr(C, packed)]
struct TaskDialog {
    size: u32,
    parent: Hwnd,
    instance: *mut c_void,
    flags: u32,
    common_buttons: u32,
    title: *const u16,
    icon: *const u16,
    heading: *const u16,
    content: *const u16,
    button_count: u32,
    buttons: *const TaskButton,
    default_button: i32,
    radio_count: u32,
    radios: *const TaskButton,
    default_radio: i32,
    verification: *const u16,
    expanded: *const u16,
    expanded_label: *const u16,
    collapsed_label: *const u16,
    footer_icon: *const u16,
    footer: *const u16,
    callback: unsafe extern "system" fn(Hwnd, u32, usize, isize, isize) -> i32,
    callback_data: isize,
    width: u32,
}

#[link(name = "comctl32")]
extern "system" {
    fn TaskDialogIndirect(
        c: *const TaskDialog,
        button: *mut i32,
        radio: *mut i32,
        checked: *mut i32,
    ) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(h: Hwnd, text: *const u16, title: *const u16, flags: u32) -> i32;
    fn SendMessageW(h: Hwnd, m: u32, w: usize, l: isize) -> isize;
    fn SetProcessDpiAwarenessContext(c: isize) -> i32;
    fn LoadIconW(module: *mut c_void, name: usize) -> *mut c_void;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

const COMMAND_LINKS_AND_CANCEL: u32 = 0x10 | 0x8;
const CANCEL: u32 = 8;
const CANCELLED: i32 = 2;
const CONSTRUCTED: u32 = 7;
const ENABLE_BUTTON: u32 = 0x46f;
const SET_ICON: u32 = 0x80;

pub struct Button<'a> {
    pub id: i32,
    pub text: &'a str,
    pub enabled: bool,
}

unsafe extern "system" fn prepare(
    h: Hwnd,
    message: u32,
    _: usize,
    _: isize,
    buttons: isize,
) -> i32 {
    if message == CONSTRUCTED {
        for size in [0, 1] {
            SendMessageW(h, SET_ICON, size, icon() as isize);
        }
        for b in (*(buttons as *const &[Button]))
            .iter()
            .filter(|b| !b.enabled)
        {
            SendMessageW(h, ENABLE_BUTTON, b.id as usize, 0);
        }
    }
    0
}

pub fn choose(
    parent: Hwnd,
    title: &str,
    heading: &str,
    content: &str,
    buttons: &[Button],
) -> io::Result<Option<i32>> {
    let labels: Vec<Vec<u16>> = buttons.iter().map(|b| wide(b.text)).collect();
    let items: Vec<TaskButton> = labels
        .iter()
        .zip(buttons)
        .map(|(l, b)| TaskButton {
            id: b.id,
            text: l.as_ptr(),
        })
        .collect();
    let (title, heading, content) = (wide(title), wide(heading), wide(content));
    let config = TaskDialog {
        size: size_of::<TaskDialog>() as u32,
        parent,
        instance: ptr::null_mut(),
        flags: COMMAND_LINKS_AND_CANCEL,
        common_buttons: CANCEL,
        title: title.as_ptr(),
        icon: ptr::null(),
        heading: heading.as_ptr(),
        content: content.as_ptr(),
        button_count: items.len() as u32,
        buttons: items.as_ptr(),
        default_button: CANCELLED,
        radio_count: 0,
        radios: ptr::null(),
        default_radio: 0,
        verification: ptr::null(),
        expanded: ptr::null(),
        expanded_label: ptr::null(),
        collapsed_label: ptr::null(),
        footer_icon: ptr::null(),
        footer: ptr::null(),
        callback: prepare,
        callback_data: &raw const buttons as isize,
        width: 0,
    };
    let mut chosen = CANCELLED;
    let result =
        unsafe { TaskDialogIndirect(&config, &mut chosen, ptr::null_mut(), ptr::null_mut()) };
    if result < 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    Ok(Some(chosen).filter(|c| *c != CANCELLED))
}

pub fn icon() -> *mut c_void {
    unsafe { LoadIconW(GetModuleHandleW(ptr::null()), 1) }
}

pub const TITLE: &str = "SteamRustHelper";

fn message(parent: Hwnd, text: &str, icon: u32) {
    unsafe { MessageBoxW(parent, wide(text).as_ptr(), wide(TITLE).as_ptr(), icon) };
}

pub fn show_error(text: &str) {
    message(ptr::null_mut(), text, 0x10);
}

pub fn show_error_over(parent: Hwnd, text: &str) {
    message(parent, text, 0x10);
}

pub fn show_info(text: &str) {
    message(ptr::null_mut(), text, 0x40);
}

pub fn use_real_pixels() {
    unsafe { SetProcessDpiAwarenessContext(-4) };
}
