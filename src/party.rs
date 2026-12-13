//! Watch party: players in a room of the companion service (ws /party/<room>)
//! keep play, pause and position together, react with emotes and sit in the
//! cinema room. Same protocol and rules as the web and TV apps: whoever acts
//! sends the state; others follow when more than 2 s apart; the last one who
//! acted repeats it every 5 s while playing.

use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::time::{Duration, Instant};

const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const DRIFT_MS: f64 = 2000.0;
const HEARTBEAT: Duration = Duration::from_secs(5);
const ECHO: Duration = Duration::from_millis(1500);
const EMOTE_SHOW: Duration = Duration::from_millis(3500);

pub const EMOTES: [(&str, &str); 8] = [("funny", "Haha"), ("love", "Amei"), ("wow", "Uau"), ("scared", "Medo"), ("sad", "Triste"), ("angry", "Raiva"), ("bored", "Tédio"), ("clap", "Palmas")];

#[derive(Clone, Debug)]
pub struct Member {
    pub id: i64,
    pub name: String,
    pub avatar: String,
}

#[derive(Default)]
struct Party {
    room: Option<String>,
    status: String,
    on: bool,
    self_id: Option<i64>,
    people: Vec<Member>,
    emotes: Vec<(i64, String, Instant)>,
    tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    /// The state last seen here: (paused, time ms, when).
    last_seen: Option<(bool, f64, Instant)>,
    applying_until: Option<Instant>,
    leader: bool,
    last_heartbeat: Option<Instant>,
    generation: u64,
}

thread_local! {
    static PARTY: RefCell<Party> = RefCell::new(Party::default());
}

fn with<T>(f: impl FnOnce(&mut Party) -> T) -> T {
    PARTY.with(|p| f(&mut p.borrow_mut()))
}

pub fn active() -> bool {
    with(|p| p.on)
}

pub fn room_code() -> String {
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
    (0..6)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ALPHABET[(seed % ALPHABET.len() as u64) as usize] as char
        })
        .collect()
}

pub fn valid_room(room: &str) -> bool {
    (3..=32).contains(&room.len()) && room.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Where the companion's party rooms are (ws://…/party/ROOM).
fn socket_url(base: &str, room: &str) -> String {
    let ws = if let Some(rest) = base.strip_prefix("https://") { format!("wss://{rest}") } else { format!("ws://{}", base.trim_start_matches("http://")) };
    format!("{ws}/party/{room}")
}

/// What to do to follow a remote state: (seek to ms, set paused).
pub fn follow_state(local_paused: bool, local_ms: f64, remote_paused: bool, remote_ms: f64, remote_age_ms: f64) -> (Option<f64>, Option<bool>) {
    let target = if remote_paused { remote_ms } else { remote_ms + remote_age_ms.max(0.0) };
    let seek = (!local_ms.is_finite() || (local_ms - target).abs() > DRIFT_MS).then(|| target.round());
    let pause = (local_paused != remote_paused).then_some(remote_paused);
    (seek, pause)
}

/// Was the change since `previous` made here (a pause or a jump)?
pub fn is_local_change(previous: (bool, f64), current: (bool, f64), elapsed_ms: f64) -> bool {
    if previous.0 != current.0 {
        return true;
    }
    let expected = if previous.0 { previous.1 } else { previous.1 + elapsed_ms };
    (current.1 - expected).abs() > DRIFT_MS
}

fn send(message: Value) {
    if let Some(tx) = with(|p| p.tx.clone()) {
        let _ = tx.send(message.to_string());
    }
}

pub fn my_avatar() -> String {
    let saved = crate::settings::get().avatar;
    if crate::avatar::valid(&saved) {
        return saved;
    }
    let code = crate::avatar::random();
    crate::settings::update(|s| s.avatar = code.clone());
    code
}

pub fn my_name() -> String {
    let name = crate::settings::get().party_name;
    if name.trim().is_empty() {
        std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_else(|_| "Convidado".into())
    } else {
        name.trim().chars().take(32).collect()
    }
}

/// Joins `room` (or creates it: rooms exist while someone is in them).
pub fn join(room: &str) {
    let room = room.trim().to_uppercase();
    if !valid_room(&room) {
        crate::screens::toast("Código de sala inválido.");
        return;
    }
    let Some(base) = crate::companion::url() else {
        set_status("Precisa do Subgen (Ajustes) para assistir junto: ele cuida das salas.");
        return;
    };
    leave();
    let generation = with(|p| {
        p.generation += 1;
        p.room = Some(room.clone());
        p.status = "Conectando à sala…".into();
        p.generation
    });
    refresh();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    with(|p| p.tx = Some(tx));
    let url = socket_url(&base, &room);
    let hello = json!({"type": "join", "name": my_name(), "media": crate::player::media_key(), "avatar": my_avatar()}).to_string();
    crate::runtime().spawn(async move {
        let post = move |message: Incoming| {
            let _ = slint::invoke_from_event_loop(move || {
                if with(|p| p.generation) == generation {
                    on_message(message);
                }
            });
        };
        let socket = match tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(url)).await {
            Ok(Ok((socket, _))) => socket,
            Ok(Err(e)) => return post(Incoming::Closed(format!("Não deu para conectar à sala: {e}"))),
            Err(_) => return post(Incoming::Closed("A sala não respondeu.".into())),
        };
        let (mut sink, mut stream) = socket.split();
        if sink.send(tokio_tungstenite::tungstenite::Message::text(hello)).await.is_err() {
            return post(Incoming::Closed("A conexão caiu.".into()));
        }
        loop {
            tokio::select! {
                outgoing = rx.recv() => match outgoing {
                    Some(text) => {
                        if sink.send(tokio_tungstenite::tungstenite::Message::text(text)).await.is_err() {
                            return post(Incoming::Closed("A conexão caiu.".into()));
                        }
                    }
                    None => {
                        let _ = sink.close().await;
                        return;
                    }
                },
                incoming = stream.next() => match incoming {
                    Some(Ok(message)) => {
                        if let Ok(text) = message.to_text() {
                            if let Ok(value) = serde_json::from_str::<Value>(text) {
                                post(Incoming::Message(value));
                            }
                        }
                    }
                    _ => return post(Incoming::Closed("A sala fechou a conexão.".into())),
                },
            }
        }
    });
}

pub fn create() {
    join(&room_code());
}

pub fn leave() {
    with(|p| {
        p.generation += 1;
        p.tx = None;
        p.on = false;
        p.room = None;
        p.people.clear();
        p.emotes.clear();
        p.last_seen = None;
        p.leader = false;
        p.status.clear();
    });
    refresh();
}

pub fn emote(id: &str) {
    if active() {
        send(json!({"type": "emote", "emote": id}));
    }
}

pub fn avatar_changed() {
    if active() {
        send(json!({"type": "avatar", "avatar": my_avatar()}));
    }
    refresh();
}

enum Incoming {
    Message(Value),
    Closed(String),
}

fn set_status(text: &str) {
    with(|p| p.status = text.to_owned());
    refresh();
}

fn on_message(message: Incoming) {
    let value = match message {
        Incoming::Closed(reason) => {
            let room = with(|p| p.room.clone());
            with(|p| {
                p.on = false;
                p.tx = None;
                p.people.clear();
                p.status = reason;
            });
            if room.is_some() {
                crate::settings::log("[party] closed");
            }
            refresh();
            return;
        }
        Incoming::Message(v) => v,
    };
    match value["type"].as_str().unwrap_or("") {
        "welcome" => {
            with(|p| {
                p.on = true;
                p.self_id = value["id"].as_i64();
                p.status = "Na sala: play, pausa e posição ficam juntos para todos.".into();
            });
            if value["state"].is_object() {
                follow(&value["state"]);
            } else {
                send_state();
            }
        }
        "members" => {
            let people: Vec<Member> = match value["people"].as_array() {
                Some(list) => list.iter().map(|m| Member { id: m["id"].as_i64().unwrap_or(-1), name: m["name"].as_str().unwrap_or("?").to_owned(), avatar: m["avatar"].as_str().unwrap_or("").to_owned() }).collect(),
                None => value["members"].as_array().into_iter().flatten().enumerate().map(|(i, n)| Member { id: -1 - i as i64, name: n.as_str().unwrap_or("?").to_owned(), avatar: String::new() }).collect(),
            };
            with(|p| p.people = people);
        }
        "state" => follow(&value),
        "emote" => {
            if let (Some(id), Some(emote)) = (value["id"].as_i64(), value["emote"].as_str()) {
                with(|p| {
                    p.emotes.retain(|(who, _, _)| *who != id);
                    p.emotes.push((id, emote.to_owned(), Instant::now()));
                });
            }
        }
        "error" => {
            let text = value["message"].as_str().unwrap_or("erro").to_owned();
            set_status(&format!("A sala recusou: {text}"));
        }
        _ => {}
    }
    refresh();
}

fn local() -> Option<(bool, f64)> {
    let mpv = crate::player::mpv()?;
    Some((mpv.get_flag("pause")?, mpv.get_f64("time-pos")? * 1000.0))
}

fn send_state() {
    let Some((paused, time)) = local() else { return };
    send(json!({"type": "state", "paused": paused, "time": time.round() as i64}));
    with(|p| {
        p.last_seen = Some((paused, time, Instant::now()));
        p.leader = true;
        p.last_heartbeat = Some(Instant::now());
    });
}

fn follow(remote: &Value) {
    let (Some(paused), Some(time)) = (remote["paused"].as_bool(), remote["time"].as_f64()) else { return };
    let Some(mpv) = crate::player::mpv() else { return };
    let (local_paused, local_ms) = local().unwrap_or((true, f64::NAN));
    // The relay forwards at once: its timestamp is about now.
    let (seek, pause) = follow_state(local_paused, local_ms, paused, time, 0.0);
    if let Some(ms) = seek {
        mpv.command(&["seek", &format!("{:.3}", ms / 1000.0), "absolute"]);
    }
    if let Some(p) = pause {
        mpv.set_flag("pause", p);
    }
    let by = remote["by"].as_str().unwrap_or("");
    with(|p| {
        p.applying_until = Some(Instant::now() + ECHO);
        p.last_seen = Some((paused, seek.unwrap_or(local_ms), Instant::now()));
        p.leader = false;
    });
    if !by.is_empty() && (seek.is_some() || pause.is_some()) {
        crate::screens::toast(&format!("{by} {}", if paused { "pausou" } else { "deu play" }));
    }
}

/// Every 250 ms while playing: local changes go to the room, the leader's
/// heartbeat, old emotes go away.
pub fn tick() {
    if !active() {
        return;
    }
    let now = Instant::now();
    if let Some((paused, time)) = local() {
        let (applying, last, leader, beat) = with(|p| (p.applying_until.is_some_and(|t| now < t), p.last_seen, p.leader, p.last_heartbeat));
        if applying {
            with(|p| p.last_seen = Some((paused, time, now)));
        } else if let Some((lp, lt, at)) = last {
            if is_local_change((lp, lt), (paused, time), now.duration_since(at).as_secs_f64() * 1000.0) {
                send_state();
            } else {
                with(|p| p.last_seen = Some((paused, time, now)));
                if leader && !paused && beat.is_none_or(|b| now.duration_since(b) >= HEARTBEAT) {
                    send_state();
                }
            }
        } else {
            with(|p| p.last_seen = Some((paused, time, now)));
        }
    }
    let expired = with(|p| {
        let before = p.emotes.len();
        p.emotes.retain(|(_, _, at)| now.duration_since(*at) < EMOTE_SHOW);
        before != p.emotes.len()
    });
    if expired {
        refresh();
    }
}

fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let letters: String = match words.as_slice() {
        [] => "?".into(),
        [one] => one.chars().take(2).collect(),
        [first, .., last] => first.chars().take(1).chain(last.chars().take(1)).collect(),
    };
    letters.to_uppercase()
}

pub fn person(name: &str, code: &str, me: bool, emote: &str) -> crate::Person {
    let look = crate::avatar::look(code);
    crate::Person {
        name: name.into(),
        initials: initials(name).into(),
        skin: look.skin.into(),
        hair: look.hair.into(),
        hair_kind: look.hair_kind,
        shirt: look.shirt.into(),
        glasses: look.glasses,
        hat: look.hat,
        me,
        emote: EMOTES.iter().find(|(id, _)| *id == emote).map(|(_, label)| crate::i18n::tr(label)).unwrap_or_default().into(),
    }
}

/// The party's part of the interface.
pub fn refresh() {
    let Some(app) = crate::screens::app() else { return };
    let (on, room, status, people, emotes, me) = with(|p| (p.on, p.room.clone().unwrap_or_default(), p.status.clone(), p.people.clone(), p.emotes.clone(), p.self_id));
    // You in the middle, the others around you, in the order they came.
    let mut seats: Vec<crate::Person> = people
        .iter()
        .map(|m| {
            let emote = emotes.iter().find(|(id, _, _)| *id == m.id).map(|(_, e, _)| e.as_str()).unwrap_or("");
            let code = if crate::avatar::valid(&m.avatar) { m.avatar.clone() } else { format!("{:x}", m.name.len() * 7919 + m.id.unsigned_abs() as usize) };
            person(&m.name, &code, Some(m.id) == me, emote)
        })
        .collect();
    if let Some(i) = seats.iter().position(|p| p.me) {
        let mine = seats.remove(i);
        seats.insert(seats.len() / 2, mine);
    }
    app.set_party_on(on);
    app.set_party_room(room.into());
    app.set_party_status(
        if status.is_empty() {
            crate::i18n::tr("Crie uma sala e passe o código, ou entre com o código de alguém. Todos precisam abrir o mesmo título.")
        } else {
            status
        }
        .into(),
    );
    app.set_party_people(slint::ModelRc::new(slint::VecModel::from(seats)));
    app.set_my_avatar(person(&my_name(), &my_avatar(), true, ""));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn following() {
        // Far apart: seek; same pause state: nothing to pause.
        assert_eq!(follow_state(false, 10_000.0, false, 20_000.0, 0.0), (Some(20_000.0), None));
        // Close enough: nothing.
        assert_eq!(follow_state(false, 10_000.0, false, 11_000.0, 0.0), (None, None));
        assert_eq!(follow_state(false, 10_000.0, true, 10_500.0, 0.0), (None, Some(true)));
    }

    #[test]
    fn local_changes() {
        assert!(is_local_change((false, 1000.0), (true, 1100.0), 100.0));
        assert!(!is_local_change((false, 1000.0), (false, 2000.0), 1000.0));
        assert!(is_local_change((false, 1000.0), (false, 60_000.0), 1000.0));
    }

    #[test]
    fn rooms() {
        let code = room_code();
        assert_eq!(code.len(), 6);
        assert!(valid_room(&code));
        assert!(!valid_room("a b"));
        assert_eq!(socket_url("http://127.0.0.1:7861", "ABC"), "ws://127.0.0.1:7861/party/ABC");
    }
}
