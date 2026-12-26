use minimal_webhelper::{
    session::{BrowserHandles, Command, Event, Session},
    wire::{fields, Field, Js, Message, Record},
};
use std::{fs, path::Path, time::Instant};

fn recorded(side: &str) -> Option<Vec<Record>> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../captures/cold-start");
    let Ok(entries) = fs::read_dir(dir) else {
        eprintln!("SKIPPED: no recording");
        return None;
    };
    let mut best = Vec::new();
    for path in entries
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "seen"))
    {
        if !path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains(&format!("_{side}_mem"))
        {
            continue;
        }
        let (seen, covered) = (
            fs::read(&path).unwrap(),
            fs::read(path.with_extension("covered")).unwrap(),
        );
        let puts: Vec<usize> = fs::read_to_string(path.with_extension("puts"))
            .unwrap()
            .lines()
            .map(|l| l.split_once(' ').unwrap().1.parse().unwrap())
            .collect();
        let (mut at, end, mut out) = (puts[0], *puts.last().unwrap(), Vec::new());
        while at + 12 <= end {
            let w = |i: usize| u32::from_le_bytes(seen[at + i..at + i + 4].try_into().unwrap());
            let next = at + 12 + w(0) as usize;
            if covered[at..at + 12].contains(&0) || next > end {
                let Some(p) = puts.iter().find(|p| **p > at) else {
                    break;
                };
                at = *p;
                continue;
            }
            if !covered[at..next].contains(&0) {
                out.push(Record {
                    id: w(4),
                    browser: w(8),
                    body: seen[at + 12..next].to_vec(),
                });
            }
            at = next;
        }
        if out.len() > best.len() {
            best = out;
        }
    }
    Some(best)
}

fn arguments(r: &Record) -> Vec<&[u8]> {
    fields(&r.body)
        .unwrap()
        .into_iter()
        .filter_map(|(n, v)| {
            if let (4, Field::Bytes(b)) = (n, v) {
                Some(b)
            } else {
                None
            }
        })
        .collect()
}

fn started() -> (Session, BrowserHandles, Vec<Record>) {
    let (mut s, mut h, now) = (
        Session::default(),
        BrowserHandles::default(),
        Instant::now(),
    );
    s.receive(
        &Record {
            id: 3,
            browser: 0,
            body: Message::default().int(1, 1).0,
        },
        &mut h,
        now,
    );
    let calls = s.tick(now + std::time::Duration::from_secs(6)).records;
    assert_eq!(calls.len(), 12);
    (s, h, calls)
}

#[test]
fn values_encode_exactly_as_steam_encodes_them() {
    let mut checked = 0;
    for side in ["client", "server"] {
        for r in recorded(side)
            .unwrap_or_default()
            .iter()
            .filter(|r| matches!(r.id, 33 | 113))
        {
            for a in arguments(r) {
                assert!(
                    Js::decode(a).is_some_and(|v| v.encode() == a),
                    "a value in message {} from {side} differs",
                    r.id
                );
                checked += 1;
            }
        }
    }
    eprintln!("{checked} values checked");
}

#[test]
fn reads_the_real_game_list() {
    let Some(records) = recorded("client") else {
        return;
    };
    let r = records
        .iter()
        .filter(|r| r.id == 33)
        .max_by_key(|r| r.body.len())
        .unwrap();
    let (mut s, mut h, calls) = started();
    assert!(calls[6].body.windows(5).any(|w| w == b"Overv"));
    let body = Message::default()
        .int(1, 65536)
        .int(2, 65536)
        .int(3, 7)
        .bytes(4, arguments(r)[0])
        .0;
    let out = s.receive(
        &Record {
            id: 33,
            browser: 65536,
            body,
        },
        &mut h,
        Instant::now(),
    );
    let [Event::Games(games)] = &out.events[..] else {
        panic!("no game list")
    };
    let installed = games.iter().filter(|g| g.installed).count();
    eprintln!("{} listed, {installed} installed", games.len());
    assert!(games.len() > 100 && installed > 0 && installed < games.len());
    assert!(games.iter().all(|g| !g.name.is_empty()));
}

fn launch(records: &[Record]) -> (Record, String) {
    let call = records
        .iter()
        .find(|r| r.id == 113 && r.body.windows(12).any(|w| w == b"Apps.RunGame"))
        .unwrap();
    let Some(Js::Str(gameid)) = Js::decode(arguments(call)[0]) else {
        panic!("no game id")
    };
    (call.clone(), gameid)
}

#[test]
fn launch_call_matches_the_recorded_one() {
    let Some(records) = recorded("server") else {
        return;
    };
    let (real, gameid) = launch(&records);
    let (mut s, ..) = started();
    let ours = s.command(Command::Launch(gameid)).records;
    assert!(ours == [real], "the launch call differs from Steam's");
}

#[test]
fn startup_calls_match_the_recorded_ones() {
    let Some(records) = recorded("server") else {
        return;
    };
    let (mut s, mut h, mut calls) = started();
    let state = [Js::str("user"), Js::Int(5), Js::Int(1)];
    let body = state
        .iter()
        .fold(Message::default().int(3, 1), |m, a| m.bytes(4, &a.encode()))
        .0;
    calls.extend(
        s.receive(
            &Record {
                id: 33,
                browser: 65536,
                body,
            },
            &mut h,
            Instant::now(),
        )
        .records,
    );
    let find = |list: &[Record], name: &str| {
        list.iter()
            .find(|r| r.id == 113 && r.body.windows(name.len()).any(|w| w == name.as_bytes()))
            .unwrap()
            .clone()
    };
    for name in ["UI.NotifyLoginWindowShown", "UI.NotifyAppInitialized"] {
        assert!(
            find(&calls, name) == find(&records, name),
            "{name} differs from Steam's"
        );
    }
    let name = "UI.NotifyStartupPainted";
    assert!(
        arguments(&find(&calls, name))[..3] == arguments(&find(&records, name))[..3],
        "{name} differs from Steam's"
    );
}

#[test]
fn startup_finishes_even_if_the_library_stays_loading() {
    let (mut s, mut h, _) = started();
    let state = [
        Js::str("user"),
        Js::Int(4),
        Js::Int(1),
        Js::Int(0),
        Js::Num(0.0),
        Js::str(""),
        Js::Bool(true),
    ];
    let body = state
        .iter()
        .fold(Message::default().int(3, 1), |m, a| m.bytes(4, &a.encode()))
        .0;
    let now = Instant::now();
    assert!(s
        .receive(
            &Record {
                id: 33,
                browser: 65536,
                body
            },
            &mut h,
            now
        )
        .records
        .is_empty());
    assert!(s
        .tick(now + std::time::Duration::from_secs(7))
        .records
        .is_empty());
    assert_eq!(
        s.tick(now + std::time::Duration::from_secs(9))
            .records
            .len(),
        4
    );
    assert!(s
        .tick(now + std::time::Duration::from_secs(20))
        .records
        .is_empty());
}

#[test]
fn exit_asks_about_the_game_that_steam_reports_as_running() {
    let (Some(records), Some(calls)) = (recorded("client"), recorded("server")) else {
        return;
    };
    let (_, gameid) = launch(&calls);
    let appid = Message::default().int(1, gameid.parse().unwrap()).0;
    let (mut s, mut h, _) = started();
    let updates = records
        .iter()
        .filter(|r| r.id == 33 && r.body.windows(appid.len()).any(|w| w == appid))
        .filter_map(|r| {
            arguments(r)
                .first()
                .copied()
                .filter(|a| matches!(Js::decode(a), Some(Js::Bytes(_))))
        });
    let (mut seen, mut name) = (Vec::new(), None);
    for a in updates {
        let body = Message::default()
            .int(1, 65536)
            .int(2, 65536)
            .int(3, 7)
            .bytes(4, a)
            .0;
        for e in s
            .receive(
                &Record {
                    id: 33,
                    browser: 65536,
                    body,
                },
                &mut h,
                Instant::now(),
            )
            .events
        {
            if let Event::Games(games) = e {
                name = games
                    .into_iter()
                    .find(|g| g.gameid == gameid)
                    .map(|g| g.name)
                    .or(name);
            }
        }
        let out = s.command(Command::ExitSteam);
        let asked = out.events.into_iter().find_map(|e| {
            if let Event::Prompt(p) = e {
                Some(p)
            } else {
                None
            }
        });
        assert_ne!(
            asked.is_some(),
            !out.records.is_empty(),
            "Steam must close only when nothing is running"
        );
        seen.push(asked);
    }
    assert!(
        seen.first().unwrap().is_none(),
        "nothing ran before the launch"
    );
    let prompt = seen.pop().unwrap().expect("the game is running at the end");
    let name = name.unwrap();
    assert!(prompt.game == name, "the question names another game");

    let out = s.command(Command::Answer {
        reply: Some(prompt.choices[0].1.clone()),
        prompt,
    });
    assert_eq!(out.records.len(), 1);
    let args: Vec<_> = arguments(&out.records[0])
        .into_iter()
        .map(|a| Js::decode(a).unwrap())
        .collect();
    assert!(
        args == [Js::Str(gameid), Js::Bool(false)],
        "the wrong game would be stopped"
    );
    let now = Instant::now();
    assert!(s
        .tick(now + std::time::Duration::from_secs(10))
        .events
        .is_empty());
    let out = s.tick(now + std::time::Duration::from_secs(30));
    assert!(
        out.records.is_empty()
            && matches!(&out.events[..], [Event::Status(t)] if t.contains(&format!("{name} did not stop")))
    );
}

fn answer(handle: u64, args: &[&[u8]]) -> Record {
    let body = Message::default().int(3, handle);
    Record {
        id: 33,
        browser: 65536,
        body: args.iter().fold(body, |m, a| m.bytes(4, a)).0,
    }
}

fn find_call(list: &[Record], name: &str) -> Record {
    let called = |r: &&Record| {
        r.id == 113
            && fields(&r.body)
                .unwrap()
                .iter()
                .any(|f| matches!(f, (3, Field::Bytes(n)) if *n == name.as_bytes()))
    };
    list.iter().rev().find(called).expect(name).clone()
}

fn resolve(call: &Record) -> u64 {
    let promise = Js::decode(arguments(call)[0]).unwrap();
    let Some(Js::Function(f)) = promise.get("resolve") else {
        panic!("no promise")
    };
    *f
}

fn logged_in(s: &mut Session, h: &mut BrowserHandles) -> Vec<Record> {
    let state = [Js::str("user"), Js::Int(5), Js::Int(1)].map(|a| a.encode());
    let state: Vec<&[u8]> = state.iter().map(Vec::as_slice).collect();
    s.receive(&answer(1, &state), h, Instant::now()).records
}

#[test]
fn friends_sign_in_matches_the_recorded_one() {
    let (Some(sent), Some(received)) = (recorded("server"), recorded("client")) else {
        return;
    };
    let logon = received
        .iter()
        .filter(|r| r.id == 33)
        .flat_map(arguments)
        .find(|a| Js::decode(a).is_some_and(|a| a.get("bLoggedOn") == Some(&Js::Bool(true))))
        .expect("no recorded logon");

    let (mut s, mut h, _) = started();
    let calls = logged_in(&mut s, &mut h);
    let mut step = |r: Record| s.receive(&r, &mut h, Instant::now()).records;
    let setting = find_call(&calls, "WebChat.GetSignIntoFriendsOnStart");
    let calls = step(answer(resolve(&setting), &[&Js::Bool(true).encode()]));
    let connection = find_call(&calls, "SharedConnection.AllocateSharedConnection");
    let calls = step(answer(resolve(&connection), &[&Js::Uint(3).encode()]));
    let register = find_call(&calls, "SharedConnection.RegisterOnLogonInfoChanged");
    let Some(Js::Function(changed)) = Js::decode(arguments(&register)[1]) else {
        panic!("no callback")
    };
    let calls = step(answer(changed, &[logon]));
    let name = "SharedConnection.SendMsgAndAwaitBinaryResponse";
    let request = arguments(&find_call(&calls, name))[1].to_vec();
    assert!(
        sent.iter()
            .filter(|r| r.id == 113)
            .any(|r| arguments(r).get(1) == Some(&&request[..])),
        "the request for friends' states differs from Steam's"
    );
    let real: Vec<Record> = sent
        .into_iter()
        .filter(|r| {
            r.id == 113
                && r.body
                    .windows(25)
                    .any(|w| w == b"SharedConnection.SendMsg\"")
        })
        .filter(|r| Js::decode(arguments(r)[0]) == Some(Js::Int(3)))
        .collect();
    assert!(
        !real.is_empty() && calls[..calls.len() - 1] == real,
        "the status differs from Steam's"
    );

    assert!(step(answer(changed, &[logon])).is_empty());
    let offline = Js::Object(vec![("bLoggedOn".into(), Js::Bool(false))]).encode();
    assert!(step(answer(changed, &[&offline])).is_empty());
    assert_eq!(step(answer(changed, &[logon])).len(), 2);
}

#[test]
fn friends_wait_for_sign_in_and_ask_again() {
    let (mut s, mut h, _) = started();
    let name = "WebChat.GetSignIntoFriendsOnStart";
    let asks = |records: &[Record]| {
        let called = |r: &&Record| r.body.windows(name.len()).any(|w| w == name.as_bytes());
        records.iter().filter(called).count()
    };
    let now = Instant::now();
    let after = |secs| now + std::time::Duration::from_secs(secs);
    let state = [Js::str("user"), Js::Int(4), Js::Int(1)].map(|a| a.encode());
    let state: Vec<&[u8]> = state.iter().map(Vec::as_slice).collect();
    assert_eq!(asks(&s.receive(&answer(1, &state), &mut h, now).records), 0);
    let calls = s.tick(after(9)).records;
    find_call(&calls, "UI.NotifyAppInitialized");
    assert_eq!(asks(&calls), 0);

    let state = [Js::str("user"), Js::Int(5), Js::Int(1)].map(|a| a.encode());
    let state: Vec<&[u8]> = state.iter().map(Vec::as_slice).collect();
    let calls = s.receive(&answer(1, &state), &mut h, after(30)).records;
    assert_eq!(asks(&calls), 1);
    assert_eq!(asks(&s.tick(after(33)).records), 0);
    let calls = s.tick(after(36)).records;
    assert_eq!(asks(&calls), 1);
    let off = answer(
        resolve(&find_call(&calls, name)),
        &[&Js::Bool(false).encode()],
    );
    s.receive(&off, &mut h, after(37));
    assert_eq!(asks(&s.tick(after(60)).records), 0);
}

#[test]
fn friends_stay_offline_when_the_setting_is_off() {
    let (mut s, mut h, _) = started();
    let calls = logged_in(&mut s, &mut h);
    let setting = find_call(&calls, "WebChat.GetSignIntoFriendsOnStart");
    let off = answer(resolve(&setting), &[&Js::Bool(false).encode()]);
    assert!(s.receive(&off, &mut h, Instant::now()).records.is_empty());
}
