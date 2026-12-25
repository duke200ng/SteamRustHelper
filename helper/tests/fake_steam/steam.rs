use std::{env, fs, io::Write, path::Path, process::Command, thread::sleep, time::Duration};

fn note(root: &Path, line: &str) {
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("fake.log"))
        .unwrap();
    writeln!(f, "{line}").unwrap();
}

fn main() {
    let me = env::current_exe().unwrap();
    let args: Vec<String> = env::args().skip(1).collect();
    if me.file_stem().unwrap() == "game" {
        return sleep(Duration::from_secs(60));
    }
    if me.file_stem().unwrap() != "steam" {
        note(
            me.ancestors().nth(4).unwrap(),
            &format!("own webhelper {}", args.join(" ")),
        );
        std::process::exit(7);
    }
    let root = me.parent().unwrap();
    let stop = root.join("stop");
    if args == ["-shutdown"] {
        note(root, "asked to close");
        if !root.join("stubborn").exists() {
            fs::write(stop, "").unwrap();
        }
        return;
    }
    note(root, &format!("started {}", args.join(" ")));
    let helper = root.join(r"bin\cef\cef.win64\steamwebhelper.exe");
    let mut child = Command::new(helper)
        .arg(format!("-steampid={}", std::process::id()))
        .arg(format!("-logdir={}", root.display()))
        .arg("two words")
        .spawn()
        .unwrap();
    for _ in 0..2400 {
        if stop.exists() {
            break;
        }
        sleep(Duration::from_millis(50));
    }
    let _ = fs::remove_file(stop);
    if let Some(s) = child.try_wait().unwrap() {
        note(root, &format!("webhelper ended with {}", s.code().unwrap()));
    }
}
