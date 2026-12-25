//! Trystero rooms: finding peers through the relay, and running several rooms over the one
//! connection two peers share. A Rust counterpart of @trystero-p2p/core's strategy,
//! signal-handler, shared-peer and room modules, for the answering side only.
//!
//! All state lives in one task (`main` feeds events in), so there are no locks.

use std::{collections::{HashMap, HashSet, VecDeque}, sync::Arc, time::Duration};

use serde_json::{Value, json};
use tokio::{sync::mpsc, time::Instant};
use tracing::{debug, info};

use crate::{
    crypto::{RoomCipher, peer_topic, random_hex, room_token, root_topic},
    identity::{Fingerprints, Handshake, Identity, Scope, Step, fingerprint_of},
    peer::{PeerCmd, PeerEvent, PeerFactory},
    relay::{RelayCmd, RelayMsg},
    wire::{Assembler, Frame, Payload, encode_action, parse_frame, presence_frame, room_frame},
};

const ANNOUNCE_WARMUP: [Duration; 3] =
    [Duration::from_millis(233), Duration::from_millis(533), Duration::from_millis(1333)];
const ANNOUNCE_EVERY: Duration = Duration::from_millis(5333);
/// "Ready" can get lost, and then one side waits forever: a waiting side repeats it, and a side
/// that is already in answers a repeat. The same as the app's Trystero patch.
const READY_REPEAT: Duration = Duration::from_secs(2);
const READY_ANSWER: &str = "again";
/// A connection no room uses is closed; phones do the same after 123 s.
const IDLE_LIMIT: Duration = Duration::from_secs(150);
/// Handshakes in progress at once, so a flood of offers cannot exhaust the machine.
const MAX_PENDING: usize = 64;
const MAX_REMOTE_TOKENS: usize = 1000;

#[derive(Debug)]
pub enum NetEvent {
    /// `key`: the signing key they proved, in rooms that ask for one.
    Joined { room: String, peer: String, key: Option<String> },
    /// Someone was kept out of a guarded room.
    Refused { room: String, reason: String },
    Left { room: String },
    Message { room: String, peer: String, action: String, payload: Value },
    /// A message on a plain relay topic from `subscribe_raw`.
    Raw { body: String },
}

/// A room for one known person. Whoever joins has to prove a key first.
pub struct Guard {
    pub our_id: String,
    pub their_id: String,
    /// The only key accepted. None: any key, or an older app that has none.
    pub key: Option<String>,
}

struct Room {
    guard: Option<Guard>,
    root: String,
    own: String,
    token: String,
    cipher: RoomCipher,
    quiet: bool,
    announced: usize,
    next_announce: Instant,
}

/// How far a peer is in one room. It is in once both sides are ready.
#[derive(Default)]
struct Entry {
    handshake: Option<Handshake>,
    key: Option<String>,
    passed: bool,
    ready: bool,
    /// When to say "ready" again, while the peer has not.
    repeat_ready: Option<Instant>,
    refused: bool,
}

impl Entry {
    fn active(&self) -> bool {
        self.passed && self.ready
    }
}

struct Conn {
    peer: String,
    cmds: mpsc::UnboundedSender<PeerCmd>,
    open: bool,
    down: bool,
    /// The room and offer this connection was negotiated through.
    room: String,
    offer_id: Option<String>,
    prints: Fingerprints,
    rooms: HashMap<String, Entry>,
    /// Rooms the peer says it is in, including ones we are not.
    remote_tokens: HashSet<String>,
    assembler: Assembler,
    nonce: u16,
    idle_since: Instant,
}

impl Conn {
    fn send(&mut self, token: &str, action: &str, payload: &Payload) {
        self.nonce = self.nonce.wrapping_add(1);
        for chunk in encode_action(action, self.nonce, payload) {
            let _ = self.cmds.send(PeerCmd::Send(room_frame(token, &chunk)));
        }
    }
}

pub struct Net {
    app_id: String,
    self_id: String,
    identity: Arc<Identity>,
    relay: mpsc::UnboundedSender<RelayCmd>,
    factory: PeerFactory,
    rooms: HashMap<String, Room>,
    /// Relay topic -> room.
    topics: HashMap<String, String>,
    tokens: HashMap<String, String>,
    raw: HashSet<String>,
    conns: HashMap<u64, Conn>,
    /// Trystero peer id -> its open connection.
    live: HashMap<String, u64>,
    next_id: u64,
    pub events: VecDeque<NetEvent>,
}

/// Our id for this run. Of two peers the one with the smaller id makes the offer, so an id
/// that sorts after every phone's means the bot only ever has to answer.
fn new_self_id() -> String {
    format!("zzzz{}", random_hex(8))
}

impl Net {
    pub fn new(app_id: &str, identity: Arc<Identity>, relay: mpsc::UnboundedSender<RelayCmd>, factory: PeerFactory) -> Self {
        Self {
            app_id: app_id.into(),
            self_id: new_self_id(),
            identity,
            relay,
            factory,
            rooms: HashMap::new(),
            topics: HashMap::new(),
            tokens: HashMap::new(),
            raw: HashSet::new(),
            conns: HashMap::new(),
            live: HashMap::new(),
            next_id: 0,
            events: VecDeque::new(),
        }
    }

    pub fn subscribe_raw(&mut self, topic: &str) {
        self.raw.insert(topic.into());
        let _ = self.relay.send(RelayCmd::Subscribe(topic.into()));
    }

    /// `quiet`: stop announcing while someone is connected (rooms for two).
    pub fn join(&mut self, room_id: &str, quiet: bool, guard: Option<Guard>) {
        if self.rooms.contains_key(room_id) {
            return;
        }
        debug!("joining {room_id}");
        let room = Room {
            guard,
            root: root_topic(&self.app_id, room_id),
            own: peer_topic(&self.app_id, room_id, &self.self_id),
            token: room_token(&self.app_id, room_id),
            cipher: RoomCipher::new(&self.app_id, room_id),
            quiet,
            announced: 0,
            next_announce: Instant::now(),
        };
        for topic in [&room.own, &room.root] {
            self.topics.insert(topic.clone(), room_id.into());
            let _ = self.relay.send(RelayCmd::Subscribe(topic.clone()));
        }
        self.tokens.insert(room.token.clone(), room_id.into());
        let token = room.token.clone();
        self.rooms.insert(room_id.into(), room);

        // Peers we already share a connection with learn of the room directly.
        for id in self.live.values().copied().collect::<Vec<_>>() {
            let conn = &self.conns[&id];
            let _ = conn.cmds.send(PeerCmd::Send(presence_frame(&token, true)));
            if conn.remote_tokens.contains(&token) {
                self.attach(id, room_id);
            }
        }
    }

    pub fn leave(&mut self, room_id: &str) {
        let Some(room) = self.rooms.remove(room_id) else { return };
        debug!("leaving {room_id}");
        for topic in [room.root, room.own] {
            self.topics.remove(&topic);
            let _ = self.relay.send(RelayCmd::Unsubscribe(topic));
        }
        self.tokens.remove(&room.token);
        for id in self.live.values().copied().collect::<Vec<_>>() {
            let Some(conn) = self.conns.get_mut(&id) else { continue };
            if conn.rooms.contains_key(room_id) {
                conn.send(&room.token, "@_leave", &Payload::Text(String::new()));
            }
            let _ = conn.cmds.send(PeerCmd::Send(presence_frame(&room.token, false)));
            self.detach(id, room_id);
        }
    }

    /// Leave everything, so phones know at once instead of waiting for a timeout.
    pub fn shutdown(&mut self) {
        for room in self.rooms.keys().cloned().collect::<Vec<_>>() {
            self.leave(&room);
        }
        for conn in self.conns.values() {
            let _ = conn.cmds.send(PeerCmd::Close);
        }
    }

    /// Send to one peer. False when it is not in the room right now.
    pub fn send(&mut self, room_id: &str, peer: &str, action: &str, payload: Value) -> bool {
        let Some(token) = self.rooms.get(room_id).map(|r| r.token.clone()) else { return false };
        let Some(conn) = self.live.get(peer).and_then(|id| self.conns.get_mut(id)) else { return false };
        if conn.down || !conn.rooms.get(room_id).is_some_and(Entry::active) {
            return false;
        }
        conn.send(&token, action, &Payload::Json(payload));
        true
    }

    /// Everyone ready to receive in a room.
    pub fn peers(&self, room_id: &str) -> Vec<String> {
        self.live
            .iter()
            .filter(|(_, id)| {
                let c = &self.conns[id];
                !c.down && c.rooms.get(room_id).is_some_and(Entry::active)
            })
            .map(|(peer, _)| peer.clone())
            .collect()
    }

    /// Announce ourselves where due, and close connections nothing uses. Call a few times a second.
    pub fn tick(&mut self) {
        let now = Instant::now();
        // A direct chat with its one friend connected needs no announcing: if they come back
        // under a new id, their own announcement finds us. This keeps us well under the
        // relay's rate limit. `quiet` rooms are those chats.
        let connected: HashSet<&String> = self.live.values()
            .flat_map(|id| self.conns[id].rooms.iter().filter(|(_, e)| e.active() && !self.conns[id].down))
            .map(|(room, _)| room)
            .collect();
        for (id, room) in self.rooms.iter_mut().filter(|(_, r)| r.next_announce <= now) {
            if room.quiet && connected.contains(id) {
                room.next_announce = now + ANNOUNCE_EVERY;
                continue;
            }
            let msg = json!({ "peerId": self.self_id }).to_string();
            let _ = self.relay.send(RelayCmd::Publish(room.root.clone(), msg));
            room.next_announce = now + *ANNOUNCE_WARMUP.get(room.announced).unwrap_or(&ANNOUNCE_EVERY);
            room.announced += 1;
        }
        for conn in self.conns.values_mut().filter(|c| c.open && !c.down) {
            let due: Vec<String> = conn.rooms.iter_mut()
                .filter(|(_, e)| e.passed && !e.ready && !e.refused && e.repeat_ready.is_some_and(|at| at <= now))
                .map(|(room, e)| {
                    e.repeat_ready = Some(now + READY_REPEAT);
                    room.clone()
                })
                .collect();
            for token in due.iter().filter_map(|room| self.rooms.get(room)).map(|r| r.token.clone()) {
                conn.send(&token, "@_hsready", &Payload::Text(String::new()));
            }
        }
        for conn in self.conns.values() {
            if conn.open && conn.rooms.is_empty() && now - conn.idle_since > IDLE_LIMIT {
                let _ = conn.cmds.send(PeerCmd::Close);
            }
        }
    }

    pub fn on_relay(&mut self, msg: RelayMsg) {
        if self.raw.contains(&msg.topic) {
            self.events.push_back(NetEvent::Raw { body: msg.body });
            return;
        }
        let Some(room_id) = self.topics.get(&msg.topic).cloned() else { return };
        let Ok(signal) = serde_json::from_str::<Value>(&msg.body) else { return };
        let field = |k: &str| signal[k].as_str().filter(|s| !s.is_empty());
        let Some(peer) = field("peerId") else { return };
        if peer == self.self_id {
            return;
        }
        let offer_id = field("offerId");

        if let Some(sealed) = field("candidate") {
            let conn = self.conns.values().find(|c| {
                c.peer == peer && c.room == room_id && c.offer_id.as_deref() == offer_id
            });
            if let Some(conn) = conn
                && let Ok(plain) = self.rooms[&room_id].cipher.decrypt(sealed)
            {
                let _ = conn.cmds.send(PeerCmd::Candidate(plain));
            }
            return;
        }
        if field("answer").is_some() {
            return; // we never offer
        }

        // Already connected (perhaps through another room): just add this room to it. A
        // connection that is down does not count; the peer may have given it up already.
        if let Some(&id) = self.live.get(peer) {
            if !self.conns[&id].down {
                self.attach(id, &room_id);
                return;
            }
            if field("offer").is_some() {
                self.drop_conn(id);
            }
        }
        let pending = self.conns.values().any(|c| !c.open && c.peer == peer && c.room == room_id);
        if pending {
            return;
        }
        match field("offer") {
            None => {
                // An announcement. Answer it personally, which makes them send the offer.
                let topic = peer_topic(&self.app_id, &room_id, peer);
                let msg = json!({ "peerId": self.self_id }).to_string();
                let _ = self.relay.send(RelayCmd::Publish(topic, msg));
            }
            Some(sealed) => {
                let Ok(offer) = self.rooms[&room_id].cipher.decrypt(sealed) else {
                    debug!("offer from {peer} does not decrypt");
                    return;
                };
                if self.conns.values().filter(|c| !c.open).count() >= MAX_PENDING {
                    debug!("too many handshakes in progress, ignoring {peer}");
                    return;
                }
                self.next_id += 1;
                let id = self.next_id;
                debug!("connection {id}: answering {peer}");
                let prints = Fingerprints {
                    theirs: fingerprint_of(&offer).unwrap_or_default(),
                    ours: String::new(),
                };
                let cmds = self.factory.answer(id, offer);
                self.conns.insert(id, Conn {
                    peer: peer.into(),
                    cmds,
                    open: false,
                    down: false,
                    room: room_id,
                    offer_id: offer_id.map(Into::into),
                    prints,
                    rooms: HashMap::new(),
                    remote_tokens: HashSet::new(),
                    assembler: Assembler::default(),
                    nonce: 0,
                    idle_since: Instant::now(),
                });
            }
        }
    }

    pub fn on_peer(&mut self, id: u64, event: PeerEvent) {
        if !self.conns.contains_key(&id) {
            return; // replaced meanwhile
        }
        match event {
            PeerEvent::Answer(sdp) => {
                let conn = self.conns.get_mut(&id).expect("checked");
                conn.prints.ours = fingerprint_of(&sdp).unwrap_or_default();
                self.signal(id, "answer", &sdp);
            }
            PeerEvent::Candidate(json) => self.signal(id, "candidate", &json),
            PeerEvent::Open => self.opened(id),
            PeerEvent::Data(data) => {
                // The first packet can overtake the notice that the channel opened.
                self.opened(id);
                self.on_data(id, &data);
            }
            PeerEvent::Down(down) => {
                debug!("connection {id}: {}", if down { "down" } else { "back" });
                if let Some(c) = self.conns.get_mut(&id) {
                    c.down = down;
                }
            }
            PeerEvent::Closed => self.drop_conn(id),
        }
    }

    fn signal(&mut self, id: u64, kind: &str, plain: &str) {
        let conn = &self.conns[&id];
        let Some(room) = self.rooms.get(&conn.room) else { return };
        let mut msg = json!({ "peerId": self.self_id });
        msg[kind] = room.cipher.encrypt(plain).into();
        if let Some(offer_id) = &conn.offer_id {
            msg["offerId"] = offer_id.as_str().into();
        }
        let topic = peer_topic(&self.app_id, &conn.room, &conn.peer);
        let _ = self.relay.send(RelayCmd::Publish(topic, msg.to_string()));
    }

    fn opened(&mut self, id: u64) {
        let Some(conn) = self.conns.get_mut(&id) else { return };
        if conn.open {
            return;
        }
        conn.open = true;
        conn.idle_since = Instant::now();
        let (peer, room) = (conn.peer.clone(), conn.room.clone());
        if let Some(&other) = self.live.get(&peer) {
            if !self.conns[&other].down {
                // Two rooms negotiated at once; keep the first, as Trystero does.
                self.drop_conn(id);
                self.attach(other, &room);
                return;
            }
            self.drop_conn(other);
        }
        info!("connection {id}: open");
        self.live.insert(peer, id);
        self.attach(id, &room);
        for r in self.rooms.values() {
            let _ = self.conns[&id].cmds.send(PeerCmd::Send(presence_frame(&r.token, true)));
        }
    }

    fn attach(&mut self, id: u64, room_id: &str) {
        let Some(room) = self.rooms.get(room_id) else { return };
        let Some(conn) = self.conns.get_mut(&id) else { return };
        if conn.rooms.contains_key(room_id) {
            return;
        }
        let mut entry = Entry::default();
        if room.guard.is_some() {
            let (handshake, hello) = Handshake::start(&self.identity);
            entry.handshake = Some(handshake);
            conn.send(&room.token, "@_hsdata", &Payload::Json(hello));
        } else {
            entry.passed = true;
            entry.repeat_ready = Some(Instant::now() + READY_REPEAT);
            conn.send(&room.token, "@_hsready", &Payload::Text(String::new()));
        }
        conn.rooms.insert(room_id.into(), entry);
    }

    /// From now on only this key gets into the room.
    pub fn pin(&mut self, room_id: &str, key: &str) {
        if let Some(guard) = self.rooms.get_mut(room_id).and_then(|r| r.guard.as_mut()) {
            guard.key = Some(key.into());
        }
    }

    /// Their next handshake message in a guarded room; None when they sent none at all, as apps
    /// from before signed identities do.
    fn handshake(&mut self, id: u64, room_id: &str, msg: Option<&Value>) {
        let Some(room) = self.rooms.get(room_id) else { return };
        let Some(conn) = self.conns.get_mut(&id) else { return };
        let Some(entry) = conn.rooms.get_mut(room_id) else { return };
        let (Some(guard), Some(handshake), false) = (&room.guard, &mut entry.handshake, entry.refused) else { return };
        let outcome = match msg {
            None if guard.key.is_some() => Err(anyhow::anyhow!("no proof from someone who has a key")),
            None => Ok(None),
            Some(msg) => {
                let scope = Scope {
                    room: room_id, our_id: &guard.our_id, their_id: &guard.their_id, prints: &conn.prints,
                };
                match handshake.receive(&self.identity, &scope, msg) {
                    Ok(Step::Reply(reply)) => {
                        conn.send(&room.token, "@_hsdata", &Payload::Json(reply));
                        return;
                    }
                    Ok(Step::Proven(key)) if guard.key.as_ref().is_some_and(|k| *k != key) =>
                        Err(anyhow::anyhow!("their key is not the one we know")),
                    Ok(Step::Proven(key)) => Ok(Some(key)),
                    Err(e) => Err(e),
                }
            }
        };
        entry.handshake = None;
        match outcome {
            Ok(key) => {
                entry.key = key;
                entry.passed = true;
                entry.repeat_ready = Some(Instant::now() + READY_REPEAT);
                conn.send(&room.token, "@_hsready", &Payload::Text(String::new()));
                self.maybe_joined(id, room_id);
            }
            Err(e) => {
                // Kept in the list so that it is not started over on the same connection.
                entry.refused = true;
                self.events.push_back(NetEvent::Refused { room: room_id.into(), reason: format!("{e:#}") });
            }
        }
    }

    fn maybe_joined(&mut self, id: u64, room_id: &str) {
        let conn = &self.conns[&id];
        if let Some(entry) = conn.rooms.get(room_id).filter(|e| e.active()) {
            self.events.push_back(NetEvent::Joined {
                room: room_id.into(), peer: conn.peer.clone(), key: entry.key.clone(),
            });
        }
    }

    fn detach(&mut self, id: u64, room_id: &str) {
        let Some(conn) = self.conns.get_mut(&id) else { return };
        conn.assembler.clear_room(room_id);
        let Some(entry) = conn.rooms.remove(room_id) else { return };
        if conn.rooms.is_empty() {
            conn.idle_since = Instant::now();
        }
        if entry.active() {
            self.events.push_back(NetEvent::Left { room: room_id.into() });
        }
    }

    fn drop_conn(&mut self, id: u64) {
        let Some(mut conn) = self.conns.remove(&id) else { return };
        let _ = conn.cmds.send(PeerCmd::Close);
        if self.live.get(&conn.peer) == Some(&id) {
            self.live.remove(&conn.peer);
            info!("connection {id}: closed");
        }
        for (room, entry) in conn.rooms.drain() {
            if entry.active() {
                self.events.push_back(NetEvent::Left { room });
            }
        }
    }

    fn on_data(&mut self, id: u64, data: &[u8]) {
        if !self.conns.contains_key(&id) {
            return;
        }
        match parse_frame(data) {
            None => {}
            Some(Frame::Presence { token, present }) => {
                let conn = self.conns.get_mut(&id).expect("checked");
                if !present {
                    conn.remote_tokens.remove(token);
                    return;
                }
                if conn.remote_tokens.len() < MAX_REMOTE_TOKENS {
                    conn.remote_tokens.insert(token.into());
                }
                if let Some(room) = self.tokens.get(token).cloned() {
                    self.attach(id, &room);
                }
            }
            Some(Frame::Room { token, payload }) => {
                let Some(room) = self.tokens.get(token).cloned() else { return };
                let conn = self.conns.get_mut(&id).expect("checked");
                match conn.assembler.push(&room, payload) {
                    Ok(None) => {}
                    Ok(Some((action, payload))) => self.on_action(id, room, token, action, payload),
                    Err(e) => {
                        debug!("connection {id}: closing, {e:#}");
                        self.drop_conn(id);
                    }
                }
            }
        }
    }

    fn on_action(&mut self, id: u64, room: String, token: &str, action: String, payload: Payload) {
        match action.as_str() {
            "@_hsready" => {
                self.attach(id, &room);
                let conn = self.conns.get_mut(&id).expect("live");
                let Some(entry) = conn.rooms.get_mut(&room) else { return };
                if entry.active() {
                    // They missed ours. The answer is marked, so two active sides never echo.
                    if !matches!(&payload, Payload::Text(t) if t == READY_ANSWER) {
                        conn.send(token, "@_hsready", &Payload::Text(READY_ANSWER.into()));
                    }
                    return;
                }
                if std::mem::replace(&mut entry.ready, true) {
                    return;
                }
                if entry.passed {
                    self.maybe_joined(id, &room);
                } else if entry.handshake.as_ref().is_some_and(Handshake::untouched) {
                    self.handshake(id, &room, None);
                }
            }
            "@_hsdata" => {
                self.attach(id, &room);
                if let Payload::Json(msg) = payload {
                    self.handshake(id, &room, Some(&msg));
                }
            }
            "@_leave" => self.detach(id, &room),
            "@_ping" => {
                let conn = self.conns.get_mut(&id).expect("live");
                conn.send(token, "@_pong", &Payload::Text(String::new()));
            }
            a if a.starts_with("@_") => {} // media and requests: not supported
            _ => {
                // Only a side that is ready sends these, so one stands in for a lost "ready".
                if let Some(entry) = self.conns.get_mut(&id).and_then(|c| c.rooms.get_mut(&room))
                    && entry.passed && !entry.ready && !entry.refused
                {
                    entry.ready = true;
                    self.maybe_joined(id, &room);
                }
                let conn = &self.conns[&id];
                if conn.rooms.get(&room).is_some_and(Entry::active)
                    && let Payload::Json(payload) = payload
                {
                    let peer = conn.peer.clone();
                    self.events.push_back(NetEvent::Message { room, peer, action, payload });
                }
            }
        }
    }
}
