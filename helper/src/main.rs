#![windows_subsystem = "windows"]
mod dialog;
mod installer;
mod launcher;
mod ui;

use minimal_webhelper::{
    ipc::{
        name_from, wait_for_data, Event as Signal, Process, Stream, CLIENT_CAPACITY,
        MASTER_CAPACITY,
    },
    session::{answer_basic, BrowserHandles, Command, Session},
    steam::{hand_back, Steam, LOG_NAME},
};
use std::{
    collections::{BTreeMap, HashSet},
    env,
    error::Error,
    fs::File,
    hash::{BuildHasher, RandomState},
    io::Write,
    path::Path,
    sync::mpsc::Receiver,
    thread,
    time::{Duration, Instant},
};

const VERSION: u32 = 1;
const CONNECT: u32 = 1;
const CONNECTED: u32 = 2;
const DISCONNECT: u32 = 3;
const SHUTDOWN: u32 = 4;
const POLL: Duration = Duration::from_millis(20);

struct Log(Option<File>, Instant);

impl Log {
    fn add(&mut self, line: &str) {
        if let Some(f) = &mut self.0 {
            let _ = writeln!(f, "{:9.3} {line}", self.1.elapsed().as_secs_f64());
        }
    }
}

struct Client {
    from_steam: Stream,
    to_steam: Stream,
}

struct Server {
    steam_pid: u32,
    master: Stream,
    signal: Signal,
    clients: BTreeMap<u32, Client>,
    handles: BrowserHandles,
    session: Session,
    ui: ui::Sender,
    log: Log,
    unhandled: HashSet<u32>,
}

impl Server {
    fn accept(&mut self) -> Result<bool, Box<dyn Error>> {
        while self.master.pending() >= 4 {
            match self.master.read_u32()? {
                CONNECT => {
                    let mut b = [0; 72];
                    self.master.read_exact(&mut b)?;
                    let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
                    let (version, pid) = (word(0), word(4));
                    if version != VERSION {
                        return Err(format!("unsupported connection version {version}").into());
                    }
                    let reply =
                        name_from(&b[8..]).ok_or("connection request has no reply stream")?;
                    if let Err(e) = self.connect(pid, reply) {
                        if pid == self.steam_pid {
                            return Err(e);
                        }
                        self.log
                            .add(&format!("client {pid} could not connect: {e}"));
                    }
                }
                DISCONNECT => {
                    let pid = self.master.read_u32()?;
                    self.log.add(&format!("client {pid} disconnected"));
                    self.clients.remove(&pid);
                }
                SHUTDOWN => return Ok(false),
                other => self.log.add(&format!("unknown connection command {other}")),
            }
        }
        Ok(true)
    }

    fn connect(&mut self, pid: u32, reply: &str) -> Result<(), Box<dyn Error>> {
        let reply = Stream::open(reply, MASTER_CAPACITY)?;
        let suffix = RandomState::new().hash_one(pid) as u16;
        let name = format!("SteamChrome_ClientStream_{pid}_{suffix}");
        let client = Client {
            from_steam: Stream::open(&format!("{name}_client"), CLIENT_CAPACITY)?,
            to_steam: Stream::open(&format!("{name}_server"), CLIENT_CAPACITY)?,
        };
        let mut b = Vec::with_capacity(72);
        b.extend(CONNECTED.to_le_bytes());
        b.extend(std::process::id().to_le_bytes());
        b.extend(name.as_bytes());
        b.resize(72, 0);
        reply.write_all(&b)?;
        self.log.add(&format!("client {pid} connected"));
        self.clients.insert(pid, client);
        Ok(())
    }

    fn deliver(&mut self, out: minimal_webhelper::session::Output) -> Result<(), Box<dyn Error>> {
        out.log.iter().for_each(|l| self.log.add(l));
        if let Some(steam) = self.clients.get(&self.steam_pid) {
            for r in &out.records {
                steam.to_steam.write_record(r)?;
            }
        }
        out.events.into_iter().for_each(|e| self.ui.send(e));
        Ok(())
    }

    fn read_clients(&mut self) -> Result<(), Box<dyn Error>> {
        let pids: Vec<u32> = self.clients.keys().copied().collect();
        for pid in pids {
            while let Some(r) = self.clients[&pid].from_steam.read_record()? {
                if self.unhandled.insert(r.id) {
                    self.log.add(&format!("first message with id {}", r.id));
                }
                if pid == self.steam_pid {
                    let out = self.session.receive(&r, &mut self.handles, Instant::now());
                    self.deliver(out)?;
                } else {
                    let mut replies = Vec::new();
                    answer_basic(&r, &mut self.handles, &mut replies);
                    for r in &replies {
                        self.clients[&pid].to_steam.write_record(r)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn run(&mut self, commands: &Receiver<Command>, steam: &Process) -> Result<(), Box<dyn Error>> {
        while steam.running() {
            if !self.accept()? {
                return Ok(());
            }
            self.read_clients()?;
            let out = self.session.tick(Instant::now());
            self.deliver(out)?;
            while let Ok(c) = commands.try_recv() {
                let out = self.session.command(c);
                self.deliver(out)?;
            }
            let streams = self.clients.values().map(|c| &c.from_steam);
            wait_for_data(
                [&self.master].into_iter().chain(streams),
                &self.signal,
                POLL,
            );
        }
        Ok(())
    }
}

fn argument(name: &str) -> Option<String> {
    env::args().find_map(|a| a.strip_prefix(name)?.strip_prefix('=').map(str::to_owned))
}

fn serve() -> Result<(), Box<dyn Error>> {
    let steam_pid = argument("-steampid")
        .ok_or("-steampid is missing")?
        .parse()?;
    let file = argument("-logdir").and_then(|d| File::create(Path::new(&d).join(LOG_NAME)).ok());
    let mut log = Log(file, Instant::now());
    log.add(&format!("started for Steam process {steam_pid}"));
    let steam = Process::open(steam_pid)?;
    let master = Stream::open(
        &format!("SteamChrome_MasterStream_spid{steam_pid}"),
        MASTER_CAPACITY,
    )?;
    if !master.created {
        return Err("another webhelper is already serving this Steam process".into());
    }
    let signal = Signal::create(&format!("SteamChrome_MasterStream_Event_spid{steam_pid}"))?;
    let (ui, sender, commands) = ui::Window::create()?;
    thread::spawn(move || {
        let mut server = Server {
            steam_pid,
            master,
            signal,
            clients: BTreeMap::new(),
            handles: BrowserHandles::default(),
            session: Session::default(),
            ui: sender,
            log,
            unhandled: HashSet::new(),
        };
        let result = server.run(&commands, &steam);
        server.log.add(&match &result {
            Ok(()) => "stopped with Steam".to_owned(),
            Err(e) => format!("failed: {e}"),
        });
        std::process::exit(i32::from(result.is_err()));
    });
    ui.run();
    Ok(())
}

fn start() -> Result<(), Box<dyn Error>> {
    let me = env::current_exe()?;
    if argument("-steampid").is_some() {
        if let Some(code) = hand_back(&me)? {
            std::process::exit(code);
        }
        return serve();
    }
    let args: Vec<String> = env::args().skip(1).collect();
    let installed = me.parent().and_then(Steam::at);
    match (
        &args.iter().map(String::as_str).collect::<Vec<_>>()[..],
        installed,
    ) {
        (["/remove", folder], _) => installer::remove_program(Path::new(folder))?,
        (["/uninstall"], Some(steam)) => installer::uninstall(&steam)?,
        (_, Some(steam)) => launcher::run(&steam, &me)?,
        (_, None) => installer::run(&me)?,
    }
    Ok(())
}

fn main() {
    dialog::use_real_pixels();
    if let Err(e) = start() {
        dialog::show_error(&e.to_string());
        std::process::exit(1);
    }
}
