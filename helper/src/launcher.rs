use crate::dialog::{choose, Button, TITLE};
use minimal_webhelper::steam::Steam;
use std::{io, path::Path, ptr, time::Duration};

const REOPEN: i32 = 1000;
const LAUNCH: i32 = 1001;
const EXIT: i32 = 1002;
const STOP: i32 = 1000;
const LEAVE: i32 = 1001;
const WAIT: i32 = 1000;
const FORCE: i32 = 1001;
const CLOSE_WAIT: Duration = Duration::from_secs(30);

pub fn run(steam: &Steam, me: &Path) -> io::Result<()> {
    let running = steam.running();
    let state = match (running, steam.swapped()) {
        (false, _) => "Steam is closed",
        (true, true) => "Steam is running with SteamRustHelper",
        (true, false) => "Steam is running normally",
    };
    let buttons = [
        Button {
            id: REOPEN,
            text: "Restart Steam with SteamRustHelper\nCloses the current session first",
            enabled: running,
        },
        Button {
            id: LAUNCH,
            text: "Start Steam with SteamRustHelper",
            enabled: !running,
        },
        Button {
            id: EXIT,
            text: "Exit Steam\nCloses the current session",
            enabled: running,
        },
    ];
    match choose(ptr::null_mut(), TITLE, TITLE, state, &buttons)? {
        Some(REOPEN) => {
            if close(steam)? {
                steam.session(me)?;
            }
        }
        Some(LAUNCH) if steam.running() => {
            return Err(io::Error::other(
                "Steam is already running. Open this menu again to restart it",
            ))
        }
        Some(LAUNCH) => steam.session(me)?,
        Some(EXIT) => drop(close(steam)?),
        _ => {}
    }
    Ok(())
}

fn close(steam: &Steam) -> io::Result<bool> {
    if steam.running() {
        let games = steam.game_names();
        if !games.is_empty() {
            let text = "This is still running, and Steam does not close it when it exits.\n\nStopping it loses anything you have not saved";
            let buttons = [
                Button {
                    id: STOP,
                    text: "Stop it and close Steam",
                    enabled: true,
                },
                Button {
                    id: LEAVE,
                    text: "Close Steam and leave it running",
                    enabled: true,
                },
            ];
            match choose(ptr::null_mut(), TITLE, &games.join(", "), text, &buttons)? {
                Some(STOP) => steam.stop_games()?,
                Some(_) => {}
                None => return Ok(false),
            }
        }
        steam.ask_to_close()?;
    }
    while !steam.wait_closed(CLOSE_WAIT) {
        let text = "It may be waiting for a game to close or for cloud saves. Ending it now can lose saves that are not uploaded yet";
        let buttons = [
            Button {
                id: WAIT,
                text: "Keep waiting",
                enabled: true,
            },
            Button {
                id: FORCE,
                text: "End Steam now",
                enabled: true,
            },
        ];
        match choose(
            ptr::null_mut(),
            TITLE,
            "Steam has not closed yet",
            text,
            &buttons,
        )? {
            Some(FORCE) => steam.kill()?,
            Some(_) => {}
            None => return Ok(false),
        }
    }
    Ok(true)
}
