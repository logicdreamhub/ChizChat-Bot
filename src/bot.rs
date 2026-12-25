//! ChizChat itself on top of rooms: accepting friends, and direct messages.
//! The counterpart in the app is src/contactManager.ts.

use std::{
    collections::{HashMap, VecDeque}, path::PathBuf, sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use serde_json::{Value, json};
use tokio::{sync::{Semaphore, mpsc}, time::Instant};
use tracing::{debug, info, warn};

use crate::{
    assistant::Assistant,
    commands::{self, Action, Request},
    config::{Config, Store, is_peer_id},
    crypto::{SideChannel, random_hex},
    faq::Faq,
    history::{From, History, Item}, picture,
    net::{Guard, Net, NetEvent},
};

/// A direct-message room nobody is in is left after this long; a knock brings us back.
const EMPTY_ROOM_LIMIT: Duration = Duration::from_secs(60);
/// The relay allows 512 topics per socket and a room needs two.
const MAX_ROOMS: usize = 150;
/// Chats rejoined at startup. More at once would hit the relay's rate limit.
const REJOIN: usize = 50;
const RESEND_AFTER: Duration = Duration::from_secs(15);
const RESEND_MAX: u32 = 5;
const MAX_WAITING: usize = 5;
const MAX_OUTBOX: usize = 100;
const MAX_SEEN: usize = 200;
const MAX_TEXT: usize = 8 * 1024;
const SCRIPTS_AT_ONCE: usize = 8;

/// A chat someone took over goes back to the bot this long after they last wrote.
const TAKEOVER_LIMIT: Duration = Duration::from_secs(30 * 60);
const MAX_LIST: usize = 200;
const PAGE: usize = 40;

/// A finished reply, on its way back from a script.
pub struct Reply {
    user: String,
    text: String,
}

/// A message without a delivery receipt yet.
struct Unconfirmed {
    id: String,
    body: Value,
    sent: Option<Instant>,
    tries: u32,
}

/// One user's conversation, in memory only.
struct Chat {
    empty_since: Option<Instant>,
    active: Instant,
    outbox: Vec<Unconfirmed>,
    /// Ids already handled; phones resend until they see our receipt.
    seen: VecDeque<String>,
    waiting: VecDeque<String>,
    running: bool,
    /// What they asked and the FAQ entries offered for it, which they pick by number.
    offered: Option<(String, Vec<usize>)>,
    /// Their app proved the key we know them by, on the current connection.
    verified: bool,
}

pub struct Bot {
    dir: PathBuf,
    config: Config,
    store: Store,
    pub net: Net,
    inbox: SideChannel,
    invite_room: String,
    chats: HashMap<String, Chat>,
    replies: mpsc::UnboundedSender<Reply>,
    slots: Arc<Semaphore>,
    history: History,
    faq: Option<Faq>,
    assistant: Option<Arc<Assistant>>,
    answers: Answers,
    /// The profile photo, as a data URL.
    photo: Option<String>,
    /// Who the owners were last told about, while nobody has replied.
    unanswered: Option<String>,
    /// Chats a person answers instead of the bot, and when they last did.
    taken: HashMap<String, Instant>,
}

fn dm_room(a: &str, b: &str) -> String {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    format!("chizchat-dm-{a}-{b}")
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Move the messages being answered to the end, as one. They may have come in before the bot's
/// previous answer, and are not saved at all when history is off.
fn put_last(history: &mut Vec<Item>, texts: &[String]) {
    for text in texts {
        if let Some(at) = history.iter().rposition(|i| i.from == From::User && i.text == *text) {
            history.remove(at);
        }
    }
    history.push(Item { id: String::new(), at: now_ms(), from: From::User, text: texts.join("\n") });
}

/// The number they chose from `count` suggestions, 0 for none of them.
fn picked(text: &str, count: usize) -> Option<usize> {
    // "2 boxes please" is not a choice.
    if text.chars().any(char::is_alphabetic) {
        return None;
    }
    text.trim_matches(|c: char| !c.is_ascii_digit()).parse().ok().filter(|n| *n <= count)
}

/// Counts the assistant's answers of one day. In memory, so a restart starts over.
#[derive(Default)]
struct Answers {
    day: String,
    total: u32,
    by_user: HashMap<String, u32>,
}

impl Answers {
    fn allow(&mut self, user: &str, day: &str, per_user: u32, per_day: u32) -> bool {
        if self.day != day {
            *self = Self { day: day.into(), ..Self::default() };
        }
        let used = self.by_user.entry(user.into()).or_default();
        if *used >= per_user || self.total >= per_day {
            return false;
        }
        *used += 1;
        self.total += 1;
        true
    }
}

impl Bot {
    pub fn new(
        dir: PathBuf, config: Config, store: Store, mut net: Net,
        replies: mpsc::UnboundedSender<Reply>,
    ) -> Result<Self> {
        let history = History::open(&dir, config.history.keep_days, now_ms())?;
        let faq = config.faq.as_ref().map(|f| Faq::load(&dir.join(&f.file), &dir.join("model"))).transpose()?;
        let assistant = match &config.ai {
            Some(ai) => Some(Arc::new(Assistant::new(&dir, &config, ai)?)),
            None => None,
        };
        let photo = config.photo.as_ref().map(|p| picture::load_photo(&dir.join(p))).transpose()?;
        let inbox = SideChannel::new(&format!("inbox|{}", store.peer_id));
        let invite_room = format!("chizchat-invite-{}", store.peer_id);
        net.subscribe_raw(&inbox.topic);
        net.join(&invite_room, false, None);
        let mut bot = Self {
            dir, config, store, net, inbox, invite_room, replies, history, faq, assistant,
            photo,
            answers: Answers::default(),
            unanswered: None,
            taken: HashMap::new(),
            chats: HashMap::new(),
            slots: Arc::new(Semaphore::new(SCRIPTS_AT_ONCE)),
        };
        // Phones that had a chat open when the last run ended may still be waiting in it, and
        // will not knock because they do not know we were gone.
        let mut recent: Vec<_> = bot.store.users.iter().map(|(id, u)| (u.last_seen, id.clone())).collect();
        recent.sort_unstable_by(|a, b| b.cmp(a));
        for (_, user) in recent.into_iter().take(REJOIN) {
            bot.open_chat(&user);
        }
        Ok(bot)
    }

    pub async fn check(&self) -> Result<()> {
        match &self.assistant {
            Some(assistant) => assistant.check().await,
            None => Ok(()),
        }
    }

    pub fn shutdown(&mut self) {
        self.net.shutdown();
    }

    /// Handle everything the network produced since the last call.
    pub fn pump(&mut self) {
        while let Some(event) = self.net.events.pop_front() {
            self.on_event(event);
        }
    }

    fn on_event(&mut self, event: NetEvent) {
        match event {
            NetEvent::Raw { body } => {
                let Ok(msg) = self.inbox.open(&body) else { return };
                let Some(from) = msg["from"].as_str() else { return };
                if msg["t"] == "knock" && self.store.users.contains_key(from) {
                    self.open_chat(from);
                }
            }
            NetEvent::Joined { room, peer, .. } if room == self.invite_room => {
                let hello = json!({ "kind": "hello", "peerId": self.store.peer_id });
                self.net.send(&room, &peer, "invite", hello);
            }
            NetEvent::Message { room, peer, action, payload } if room == self.invite_room => {
                if action == "invite" && payload["kind"] == "friend-request" {
                    self.on_friend_request(&peer, &payload["data"]);
                }
            }
            NetEvent::Refused { room, reason } => {
                if let Some(user) = self.user_of(&room) {
                    warn!(
                        "refused a connection claiming to be {}: {reason}. If they restored ChizChat \
                         without its keys, stop the bot and run: forget-key {user}", self.label(&user)
                    );
                }
            }
            NetEvent::Joined { room, key, .. } => {
                if let Some(user) = self.user_of(&room) {
                    if let Some(key) = &key {
                        // Pinned even if saving fails: this run must not accept another key.
                        self.net.pin(&room, key);
                        if let Err(e) = self.store.set_key(&user, key) {
                            warn!("cannot save users: {e:#}");
                        }
                    }
                    info!("{} connected{}", self.label(&user), if key.is_some() { "" } else { " (older app, not verified)" });
                    let chat = self.chat(&user);
                    chat.empty_since = None;
                    chat.verified = key.is_some();
                    if let Err(e) = self.store.seen(&user) {
                        warn!("cannot save users: {e:#}");
                    }
                    // On every connection, so that a new name or photo reaches everyone.
                    let profile = json!({ "name": self.config.name, "avatar": self.photo });
                    self.send(&user, json!({ "kind": "profile-update", "data": profile }));
                    self.flush(&user, true);
                    self.notify(&user);
                    self.send_owner_state(&user);
                }
            }
            NetEvent::Left { room } => {
                if let Some(user) = self.user_of(&room)
                    && self.net.peers(&room).is_empty()
                {
                    info!("{} disconnected", self.label(&user));
                    self.chat(&user).empty_since = Some(Instant::now());
                }
            }
            NetEvent::Message { room, action, payload, .. } => {
                if action == "dm" && let Some(user) = self.user_of(&room) {
                    self.on_dm(&user, &payload);
                }
            }
        }
    }

    fn on_friend_request(&mut self, peer: &str, from: &Value) {
        let Some(id) = from["peerId"].as_str().filter(|id| is_peer_id(id)) else { return };
        if id == self.store.peer_id {
            return;
        }
        let id = id.to_string();
        let known = self.store.users.contains_key(&id);
        let mut accept = known || self.config.accept_new_users;
        if accept && !known {
            let name: String = from["name"].as_str().unwrap_or("").trim().chars()
                .filter(|c| !c.is_control()).take(60).collect();
            // Accepting without having saved them would strand them after a restart.
            if let Err(e) = self.store.add_user(&id, &name, from["key"].as_str()) {
                warn!("cannot save new user: {e:#}");
                accept = false;
            }
        }
        let room = self.invite_room.clone();
        if !accept {
            let no = json!({ "kind": "friend-decline", "data": { "peerId": self.store.peer_id } });
            self.net.send(&room, peer, "invite", no);
            return;
        }
        let me = json!({ "peerId": self.store.peer_id, "name": self.config.name, "avatar": self.photo });
        self.net.send(&room, peer, "invite", json!({ "kind": "friend-accept", "data": me }));
        self.open_chat(&id);
        if !known {
            info!("{} added the bot", self.label(&id));
            if !self.config.welcome.is_empty() {
                let welcome = self.config.welcome.clone();
                self.say(&id, &welcome, From::Bot);
            }
            self.notify(&id);
        }
    }

    fn on_dm(&mut self, user: &str, payload: &Value) {
        self.chat(user).active = Instant::now();
        let data = &payload["data"];
        match payload["kind"].as_str() {
            Some("dm") => self.on_messages(user, std::slice::from_ref(data)),
            Some("dm-sync") => {
                if let Some(list) = data.as_array() {
                    self.on_messages(user, list);
                }
            }
            Some("delivery_receipt") => {
                if let Some(ids) = data["ids"].as_array() {
                    self.chat(user).outbox.retain(|m| !ids.iter().any(|i| i == m.id.as_str()));
                }
            }
            Some("bot") => self.on_owner_request(user, data),
            // Read receipts, typing, calls, profile and Quiver cards: nothing to do.
            _ => {}
        }
    }

    fn on_messages(&mut self, user: &str, msgs: &[Value]) {
        let ids: Vec<&str> = msgs.iter().filter_map(|m| m["id"].as_str()).collect();
        if ids.is_empty() {
            return;
        }
        // Receipts first, also for repeats: a missing receipt is why they were repeated.
        self.send(user, json!({ "kind": "delivery_receipt", "data": { "ids": ids } }));
        for msg in msgs {
            let Some(id) = msg["id"].as_str() else { continue };
            let chat = self.chat(user);
            if chat.seen.iter().any(|s| s == id) {
                continue;
            }
            chat.seen.push_back(id.into());
            if chat.seen.len() > MAX_SEEN {
                chat.seen.pop_front();
            }
            // `auto` marks an automatic reply: answering those would have two bots talk forever.
            let is_text = msg["type"].as_str().is_none_or(|t| t == "text");
            let auto = !msg["auto"].is_null() && msg["auto"] != false;
            let text = msg["text"].as_str().unwrap_or("").trim();
            if !is_text || auto || text.is_empty() {
                continue;
            }
            if let Some(code) = text.strip_prefix("/owner").filter(|r| r.is_empty() || r.starts_with(' ')) {
                self.on_owner_code(user, code);
                continue;
            }
            if text.len() <= MAX_TEXT {
                let at = now_ms();
                self.record(user, Item { id: random_hex(8), at, from: From::User, text: text.into() });
                if self.taken.contains_key(user) {
                    continue;
                }
            }
            let chat = self.chat(user);
            if chat.waiting.len() >= MAX_WAITING || text.len() > MAX_TEXT {
                debug!("message from {user} dropped (too many or too long)");
                continue;
            }
            chat.waiting.push_back(text.into());
        }
        self.next(user);
    }

    /// Start on the user's next message, one at a time so replies keep their order.
    fn next(&mut self, user: &str) {
        let chat = self.chat(user);
        if chat.running {
            return;
        }
        while let Some(text) = self.chat(user).waiting.pop_front() {
            let verified = self.chat(user).verified;
            let offered = std::mem::take(&mut self.chat(user).offered);
            if let Some((asked, list)) = offered
                && let Some(n) = picked(&text, list.len())
            {
                match self.faq.as_ref().and_then(|f| Some(f.entries[*list.get(n.checked_sub(1)?)?].answer.clone())) {
                    Some(answer) => self.say(user, &answer, From::Bot),
                    None => {
                        info!("{}: none of the choices fit", self.label(user));
                        self.no_answer(user, &asked);
                    }
                }
                continue;
            }
            let routed = commands::route(&self.config, self.faq.as_ref(), &text, verified);
            if let Some(why) = routed.why {
                info!("{}: the FAQ {why}", self.label(user));
            }
            // An owner answering a customer here, where only the bot can read it.
            let understood = match &routed.action {
                Action::Run { .. } => true,
                Action::Reply(reply) => *reply != self.config.fallback,
                Action::Ask | Action::Suggest(_) | Action::NoAnswer => false,
            };
            if !understood
                && let Some(customer) = self.waiting_for(user)
            {
                self.say(user, &format!("Only I can read this. To reply to {customer}, tap \"Bot chats\" at the top of this chat."), From::Bot);
                continue;
            }
            match routed.action {
                Action::Reply(reply) => self.say(user, &reply, From::Bot),
                Action::Run { command, word, args } => {
                    info!("{} ran {word:?}", self.label(user));
                    self.chat(user).running = true;
                    self.send(user, json!({ "kind": "typing", "data": { "on": true } }));
                    let user_name = self.store.users.get(user).map_or(String::new(), |u| u.name.clone());
                    let req = Request { user_id: user.into(), user_name, text, verified };
                    let (dir, replies, slots) = (self.dir.clone(), self.replies.clone(), self.slots.clone());
                    let user = user.to_string();
                    tokio::spawn(async move {
                        let _slot = slots.acquire().await;
                        let text = commands::reply(dir, command, word, args, req).await;
                        let _ = replies.send(Reply { user, text });
                    });
                    return;
                }
                Action::Ask => {
                    self.ask(user, text, verified);
                    return;
                }
                Action::Suggest(list) => {
                    // Not "1." or "1)": ChizChat shows those as a list and numbers it again, so 0 became 4.
                    let mut out = String::from("Did you mean one of these? Reply with its number.");
                    for (n, i) in list.iter().enumerate() {
                        out += &format!("\n{} - {}", n + 1, self.faq.as_ref().map_or("", |f| f.entries[*i].question()));
                    }
                    out += "\n0 - None of these";
                    self.chat(user).offered = Some((text, list));
                    self.say(user, &out, From::Bot);
                }
                Action::NoAnswer => self.no_answer(user, &text),
            }
        }
    }

    /// The customer an owner was last told about, until someone replies.
    fn waiting_for(&self, owner: &str) -> Option<String> {
        let customer = self.unanswered.as_ref()?;
        self.is_live_owner(owner).then(|| self.name_of(customer))
    }

    fn no_answer(&mut self, user: &str, asked: &str) {
        // Promise a person only when one can see it.
        // Owners trying out the bot need no staff.
        let staff = self.history.enabled() && !self.store.is_owner(user) && self.store.users.values().any(|u| u.owner);
        let text = match &self.config.faq {
            Some(faq) if staff => faq.no_answer.clone(),
            _ => self.config.fallback.clone(),
        };
        if staff {
            if self.set_needs_staff(user, true) {
                // A normal message, so that their phone shows a notification. Once per flag.
                let asked: String = asked.chars().take(200).collect();
                let note = format!("{} asked something I can't answer: \"{asked}\"\nYou can reply in Bot chats.", self.name_of(user));
                let owners: Vec<_> = self.store.users.iter()
                    .filter(|(id, u)| u.owner && *id != user).map(|(id, _)| id.clone()).collect();
                self.unanswered = Some(user.into());
                for owner in owners {
                    self.say(&owner, &note, From::Bot);
                }
            }
        }
        self.say(user, &text, From::Bot);
    }

    /// Whether that changed anything.
    fn set_needs_staff(&mut self, user: &str, on: bool) -> bool {
        match self.store.set_needs_staff(user, on) {
            Ok(true) => {
                if on {
                    info!("{} needs an answer from a person", self.label(user));
                }
                self.tell_owners(json!({ "t": "needs-staff", "user": user, "on": on }));
                true
            }
            Ok(false) => false,
            Err(e) => {
                warn!("cannot save users: {e:#}");
                false
            }
        }
    }

    /// Hand the conversation to the assistant.
    fn ask(&mut self, user: &str, text: String, verified: bool) {
        let (Some(ai), Some(assistant)) = (&self.config.ai, self.assistant.clone()) else { return };
        // In the server's time zone.
        let today = jiff::ZonedDateTime::now().strftime("%A, %Y-%m-%d").to_string();
        if !self.answers.allow(user, &today, ai.daily_answers_per_user, ai.daily_answers) {
            warn!("daily answer limit reached for {}", self.label(user));
            self.say(user, "I can't answer more questions today. Please try again tomorrow.", From::Bot);
            self.next(user);
            return;
        }
        // Questions sent meanwhile are answered in one go.
        let mut texts = vec![text];
        let (config, faq) = (&self.config, self.faq.as_ref());
        if let Some(chat) = self.chats.get_mut(user) {
            while chat.waiting.front().is_some_and(|t| matches!(commands::route(config, faq, t, verified).action, Action::Ask)) {
                texts.extend(chat.waiting.pop_front());
            }
        }
        let mut history = self.history.page(user, None, PAGE).map(|(items, _)| items).unwrap_or_default();
        put_last(&mut history, &texts);
        let text = texts.join("\n");
        info!("{} asked the assistant", self.label(user));
        self.chat(user).running = true;
        self.send(user, json!({ "kind": "typing", "data": { "on": true } }));
        let req = Request { user_id: user.into(), user_name: self.name_of(user), text, verified };
        let (dir, replies, slots) = (self.dir.clone(), self.replies.clone(), self.slots.clone());
        let user = user.to_string();
        tokio::spawn(async move {
            let _slot = slots.acquire().await;
            let text = assistant.answer(&dir, history, req, today).await;
            let _ = replies.send(Reply { user, text });
        });
    }

    pub fn on_reply(&mut self, reply: Reply) {
        self.chat(&reply.user).running = false;
        // Someone took over while the script ran: theirs is the answer now.
        if reply.text.is_empty() || self.taken.contains_key(&reply.user) {
            self.send(&reply.user, json!({ "kind": "typing", "data": { "on": false } }));
        } else {
            self.say(&reply.user, &reply.text, From::Bot);
        }
        self.next(&reply.user);
    }

    /// Queue a chat message and send it now if they are connected, else when they next are.
    fn say(&mut self, user: &str, text: &str, from: From) {
        let id = random_hex(8);
        self.record(user, Item { id: id.clone(), at: now_ms(), from, text: text.into() });
        let body = json!({
            "id": id,
            "senderId": self.store.peer_id,
            "senderName": self.config.name,
            "text": text,
            "timestamp": now_ms(),
            "type": "text",
        });
        let outbox = &mut self.chat(user).outbox;
        if outbox.len() >= MAX_OUTBOX {
            outbox.remove(0);
        }
        outbox.push(Unconfirmed { id, body, sent: None, tries: 0 });
        self.flush(user, false);
    }

    /// Send what has not been sent, and resend what was never confirmed.
    fn flush(&mut self, user: &str, reconnected: bool) {
        let room = dm_room(&self.store.peer_id, user);
        let peers = self.net.peers(&room);
        if peers.is_empty() {
            return;
        }
        let Some(chat) = self.chats.get_mut(user) else { return };
        for m in &mut chat.outbox {
            let due = m.sent.is_none_or(|at| reconnected || at.elapsed() > RESEND_AFTER);
            if !due || m.tries >= RESEND_MAX {
                continue;
            }
            m.sent = Some(Instant::now());
            m.tries += 1;
            for peer in &peers {
                self.net.send(&room, peer, "dm", json!({ "kind": "dm", "data": m.body }));
            }
        }
        chat.outbox.retain(|m| m.tries < RESEND_MAX || m.sent.is_some_and(|at| at.elapsed() < RESEND_AFTER));
    }

    /// Tell a user, once, that messages are saved.
    fn notify(&mut self, user: &str) {
        if !self.history.enabled() || self.store.users.get(user).is_none_or(|u| u.notified) {
            return;
        }
        let notice = self.config.history.notice.clone();
        self.say(user, &notice, From::Bot);
        if let Err(e) = self.store.set_notified(user) {
            warn!("cannot save users: {e:#}");
        }
    }

    /// Save a message and show it to owners who are connected.
    fn record(&mut self, user: &str, item: Item) {
        if !self.history.enabled() {
            return;
        }
        if let Err(e) = self.history.add(user, &item) {
            warn!("cannot save history: {e:#}");
        }
        self.tell_owners(json!({ "t": "message", "user": user, "name": self.name_of(user), "item": item }));
    }

    fn name_of(&self, user: &str) -> String {
        self.store.users.get(user).map_or(String::new(), |u| u.name.clone())
    }

    fn tell_owners(&mut self, data: Value) {
        for owner in self.store.users.iter().filter(|(_, u)| u.owner).map(|(id, _)| id.clone()).collect::<Vec<_>>() {
            if self.is_live_owner(&owner) {
                self.send(&owner, json!({ "kind": "bot", "data": data }));
            }
        }
    }

    /// An owner whose app proved it on this connection.
    fn is_live_owner(&self, user: &str) -> bool {
        self.store.is_owner(user) && self.chats.get(user).is_some_and(|c| c.verified)
    }

    fn send_owner_state(&mut self, user: &str) {
        let owner = self.is_live_owner(user) && self.history.enabled();
        if owner {
            self.send(user, json!({ "kind": "bot", "data": { "t": "owner", "on": true } }));
            // For the count on the Bot chats bar.
            let list = self.chat_list();
            self.send(user, json!({ "kind": "bot", "data": list }));
        }
    }

    fn on_owner_code(&mut self, user: &str, code: &str) {
        let answer = if !self.chat(user).verified {
            "Please update ChizChat first, so I can be sure it is you."
        } else if !self.history.enabled() {
            "Chats are not saved on this bot, so there is nothing to show."
        } else {
            match self.store.take_owner_code(code).and_then(|ok| {
                if ok { self.store.set_owner(user, true)?; }
                Ok(ok)
            }) {
                Ok(true) => {
                    warn!("{} is now an owner", self.label(user));
                    self.send_owner_state(user);
                    "You can now read this bot's chats. Tap \"Bot chats\" at the top of this chat."
                }
                Ok(false) => "That code is wrong or no longer valid. Make a new one on the server with: owner-code",
                Err(e) => {
                    warn!("owner code: {e:#}");
                    "Sorry, something went wrong on our side."
                }
            }
        };
        self.say(user, answer, From::Bot);
    }

    fn on_owner_request(&mut self, owner: &str, data: &Value) {
        if !self.is_live_owner(owner) || !self.history.enabled() {
            self.send(owner, json!({ "kind": "bot", "data": { "t": "owner", "on": false } }));
            return;
        }
        let user = data["user"].as_str().filter(|u| self.store.users.contains_key(*u));
        let reply = match (data["t"].as_str(), user) {
            (Some("list"), _) => self.chat_list(),
            (Some("open"), Some(user)) => match self.history.page(user, data["before"].as_str(), PAGE) {
                Ok((items, more)) => {
                    let user = user.to_string();
                    self.set_needs_staff(&user, false);
                    json!({ "t": "history", "user": user, "before": data["before"], "items": items, "more": more })
                }
                Err(e) => {
                    warn!("cannot read history: {e:#}");
                    return;
                }
            },
            (Some("take"), Some(user)) => {
                let user = user.to_string();
                self.set_taken(&user, data["on"] == true, owner);
                return;
            }
            (Some("say"), Some(user)) => {
                let text = data["text"].as_str().unwrap_or("").trim();
                if text.is_empty() || text.len() > MAX_TEXT {
                    return;
                }
                let user = user.to_string();
                self.set_taken(&user, true, owner);
                self.open_chat(&user);
                if self.unanswered.as_ref() == Some(&user) {
                    self.unanswered = None;
                }
                self.say(&user, text, From::Staff);
                return;
            }
            _ => return,
        };
        self.send(owner, json!({ "kind": "bot", "data": reply }));
    }

    fn chat_list(&self) -> Value {
        let mut chats: Vec<_> = self.store.users.iter()
            .filter_map(|(id, u)| Some((self.history.last(id)?, id, u))).collect();
        chats.sort_unstable_by_key(|(last, ..)| std::cmp::Reverse(last.at));
        let chats: Vec<_> = chats.into_iter().take(MAX_LIST).map(|(last, id, u)| json!({
            "user": id, "name": u.name, "taken": self.taken.contains_key(id), "needsStaff": u.needs_staff,
            "at": last.at, "from": last.from, "text": last.text.chars().take(120).collect::<String>(),
        })).collect();
        json!({ "t": "list", "chats": chats })
    }

    /// While taken, the bot itself stays silent in that chat.
    fn set_taken(&mut self, user: &str, on: bool, by: &str) {
        let was = self.taken.remove(user).is_some();
        if on {
            self.taken.insert(user.into(), Instant::now());
            self.chat(user).waiting.clear();
        }
        if was != on {
            info!("{} {} the chat with {}", self.label(by), if on { "took over" } else { "gave back" }, self.label(user));
            self.tell_owners(json!({ "t": "taken", "user": user, "on": on }));
        }
    }

    fn send(&mut self, user: &str, payload: Value) {
        let room = dm_room(&self.store.peer_id, user);
        for peer in self.net.peers(&room) {
            self.net.send(&room, &peer, "dm", payload.clone());
        }
    }

    pub fn tick(&mut self) {
        self.net.tick();
        let idle = |t: &Instant| t.elapsed() > TAKEOVER_LIMIT;
        for user in self.taken.iter().filter(|(_, t)| idle(t)).map(|(u, _)| u.clone()).collect::<Vec<_>>() {
            self.set_taken(&user, false, "nobody");
        }
        for user in self.chats.keys().cloned().collect::<Vec<_>>() {
            self.flush(&user, false);
            let chat = &self.chats[&user];
            // Kept while a reply is still owed, so it is there when they come back.
            if chat.empty_since.is_some_and(|t| t.elapsed() > EMPTY_ROOM_LIMIT) {
                self.net.leave(&dm_room(&self.store.peer_id, &user));
                if chat.outbox.is_empty() && !chat.running {
                    self.chats.remove(&user);
                }
            }
        }
    }

    fn open_chat(&mut self, user: &str) {
        let room = dm_room(&self.store.peer_id, user);
        let empty = self.net.peers(&room).is_empty();
        let chat = self.chat(user);
        chat.active = Instant::now();
        if empty {
            chat.empty_since = Some(Instant::now());
        }
        let guard = Guard {
            our_id: self.store.peer_id.clone(),
            their_id: user.into(),
            key: self.store.users.get(user).and_then(|u| u.key.clone()),
        };
        self.net.join(&room, true, Some(guard));
        if self.chats.len() > MAX_ROOMS
            && let Some(oldest) = self.chats.iter().filter(|(_, c)| !c.running)
                .min_by_key(|(_, c)| c.active).map(|(u, _)| u.clone())
        {
            self.net.leave(&dm_room(&self.store.peer_id, &oldest));
            self.chats.remove(&oldest);
        }
    }

    fn chat(&mut self, user: &str) -> &mut Chat {
        self.chats.entry(user.into()).or_insert_with(|| Chat {
            empty_since: Some(Instant::now()),
            active: Instant::now(),
            outbox: Vec::new(),
            seen: VecDeque::new(),
            waiting: VecDeque::new(),
            running: false,
            offered: None,
            verified: false,
        })
    }

    fn user_of(&self, room: &str) -> Option<String> {
        let (a, b) = room.strip_prefix("chizchat-dm-")?.split_at_checked(25)?;
        let b = b.strip_prefix('-')?;
        let user = if a == self.store.peer_id { b } else { a };
        self.store.users.contains_key(user).then(|| user.to_string())
    }

    fn label(&self, user: &str) -> String {
        let name = self.store.users.get(user).map_or("", |u| &u.name);
        format!("{} ({user})", if name.is_empty() { "Someone" } else { name })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answered_messages_go_last() {
        let item = |from, text: &str| Item { id: String::new(), at: 0, from, text: text.into() };
        let mut h = vec![item(From::User, "one"), item(From::User, "two"), item(From::User, "three"), item(From::Bot, "re: one")];
        put_last(&mut h, &["two".into(), "three".into()]);
        let texts: Vec<_> = h.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(texts, ["one", "re: one", "two\nthree"]);
        let mut h = Vec::new();
        put_last(&mut h, &["hi".into()]);
        assert_eq!(h.len(), 1);
    }

    #[test]
    fn choices() {
        for (text, choice) in [("2", Some(2)), (" 1. ", Some(1)), ("#3", Some(3)), ("0", Some(0)), ("4", None), ("2 boxes", None), ("1 2", None), ("👍", None)] {
            assert_eq!(picked(text, 3), choice, "{text}");
        }
    }

    #[test]
    fn daily_limits() {
        let mut a = Answers::default();
        assert!(a.allow("ana", "1", 2, 3) && a.allow("ana", "1", 2, 3) && !a.allow("ana", "1", 2, 3));
        assert!(a.allow("ben", "1", 2, 3) && !a.allow("ben", "1", 2, 3), "total");
        assert!(a.allow("ana", "2", 2, 3), "next day");
    }
}
