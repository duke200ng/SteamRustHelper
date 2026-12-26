# SteamRustHelper
Unofficial Rust replacement for steamwebhelper.exe.
Has the same function as the mini gameslist bundled with steam, lists your installed games and lets you launch them, without the extensive RAM and CPU usage WebHelper is known for.
Should help a lot in low-end machines.

<img src="images/games-list.png" width="420" alt="The games list with search, an installed-only filter, and Exit Steam and Launch buttons">
<img src="images/menu.png" width="360" alt="The menu that restarts, starts or exits Steam">

# Requirements
x86-64 or ARM64 Windows, with a Steam account already in place (currently does not support logging in)

# Usage
Installer asks for steamwebhelper.exe path, adds shortcuts and uninstall options.
The program itself has a menu, which you can choose to restart the current Steam instance with RustHelper, or if it's closed, start a new Steam instance with RustHelper. If Steam is frozen and RustHelper doesn't respond, you can also use this menu to close it.

# How it works
steamwebhelper.exe is swapped for the session and is restored when Steam is closed. If the launcher crashes, the original is restored next time Steam starts. During the session, Steam is launched with the argument "-noverifyfiles" passed.

# Limitations (current and to be updated)
Unable to sign-in, purchase games through store, install games or updates, chat with friends, notifications or steam overlay. Friends list in CS2 does not appear (though invites through friend codes work). You will also appear Online even if you set Invisible or Away in normal steam before the launcher ran.
The menu does not detect non-Steam games when closing Steam.
As any mod, an update has the possibility of breaking it for some time.

# Building it yourself
Install Rust with the MSVC toolchain, then run **cargo build --release**. Rename target\release\SteamRustHelper.exe to SteamRustHelper-Setup.exe to get the installer.
**cargo test --release** opens windows for about 40 secs, five tests skip themselves without a private recording.
