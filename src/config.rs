//! bot.toml, and the bot's saved identity and users in data/.

use std::{collections::BTreeMap, fs, io::Write, path::{Path, PathBuf}, sync::Arc};

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{crypto::random_hex, identity::{Identity, is_key}};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub name: String,
    /// A picture file, shown as the bot's profile photo.
    pub photo: Option<String>,
    #[serde(default)]
    pub welcome: String,
    #[serde(default = "default_fallback")]
    pub fallback: String,
    #[serde(default = "yes")]
    pub accept_new_users: bool,
    #[serde(default = "default_relay")]
    pub relay: String,
    #[serde(default = "default_ice")]
    pub ice: Vec<IceServer>,
    #[serde(default)]
    pub history: HistoryConfig,
    pub faq: Option<FaqConfig>,
    pub ai: Option<AiConfig>,
    #[serde(default, rename = "command")]
    pub commands: Vec<Command>,
}

/// Free answers from a file of questions and answers.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaqConfig {
    pub file: String,
    /// Sent when nothing fits, and an owner can see the chat to answer it.
    #[serde(default = "default_no_answer")]
    pub no_answer: String,
}

fn default_no_answer() -> String {
    "Sorry, I don't have an answer to that. I've told our staff, and they can reply to you here.".into()
}

/// The AI assistant. Without this section the bot only answers commands.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiConfig {
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_effort")]
    pub effort: String,
    /// What the assistant should know and how it should behave.
    pub instructions: String,
    /// A folder of .md and .txt files it answers from.
    #[serde(default)]
    pub documents: String,
    /// Another server that speaks Anthropic's Messages API, such as one running a local model.
    pub base_url: Option<String>,
    /// Anyone with the invite can write to the bot, and every answer costs money.
    #[serde(default = "default_per_user")]
    pub daily_answers_per_user: u32,
    #[serde(default = "default_per_day")]
    pub daily_answers: u32,
}

fn default_model() -> String {
    "claude-opus-5-6".into()
}
fn default_effort() -> String {
    "medium".into()
}
fn default_per_user() -> u32 {
    50
}
fn default_per_day() -> u32 {
    1000
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HistoryConfig {
    /// Zero stores nothing, and owners cannot read chats.
    pub keep_days: u32,
    /// Sent once to every user, so nobody is read without knowing.
    pub notice: String,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self { keep_days: 90, notice: "Messages with this bot are saved, and our staff can read and answer them.".into() }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IceServer {
    pub urls: Vec<String>,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub credential: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    #[serde(rename = "match")]
    pub words: Vec<String>,
    #[serde(default)]
    pub description: String,
    /// Program and arguments. Never passed through a shell.
    pub run: Vec<String>,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
    /// Only for users whose app proved who they are (see docs/security.md).
    #[serde(default)]
    pub verified_only: bool,
}

fn yes() -> bool {
    true
}
fn default_timeout() -> u64 {
    15
}
fn default_fallback() -> String {
    "Sorry, I don't know that one. Send \"help\" to see what I can do.".into()
}
fn default_relay() -> String {
    "wss://quiver.conewer.com/signal".into()
}
/// The STUN servers Trystero uses by default.
fn default_ice() -> Vec<IceServer> {
    let urls = ["stun:stun.l.google.com:19302", "stun:stun.cloudflare.com:3478"];
    vec![IceServer {
        urls: urls.map(String::from).to_vec(),
        username: String::new(),
        credential: String::new(),
    }]
}

impl Config {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join("bot.toml");
        let text = fs::read_to_string(&path).with_context(|| {
            format!("cannot read {} (create one with `chizchat-bot init`)", path.display())
        })?;
        Self::parse(&text).with_context(|| format!("in {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let mut config: Config = toml::from_str(text)?;
        config.name = config.name.trim().to_string();
        if config.name.is_empty() || config.name.chars().count() > 60 {
            bail!("name must be 1 to 60 characters");
        }
        if config.history.keep_days > 0 && config.history.notice.trim().is_empty() {
            bail!("history needs a `notice` that tells users their messages are saved");
        }
        let mut seen = std::collections::HashSet::new();
        seen.insert("help".to_string());
        for c in &mut config.commands {
            if c.run.is_empty() || c.words.is_empty() {
                bail!("every [[command]] needs `match` and `run`");
            }
            for w in &mut c.words {
                *w = w.trim().to_lowercase();
                if w.is_empty() || w.contains(char::is_whitespace) {
                    bail!("command words must be single words: {w:?}");
                }
                if !seen.insert(w.clone()) {
                    bail!("command word used twice (\"help\" is built in): {w:?}");
                }
            }
        }
        Ok(config)
    }
}

#[derive(Serialize, Deserialize)]
struct SavedIdentity {
    peer_id: String,
    /// The private signing key. Missing in files from before signed identities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub name: String,
    /// Unix time they last connected.
    #[serde(default)]
    pub last_seen: u64,
    /// The signing key they proved. From then on nobody else can connect as them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// May read and answer everyone's chats.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owner: bool,
    /// Has been told that messages are saved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notified: bool,
    /// Asked something the bot could not answer, and no owner has looked yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_staff: bool,
}

pub const OWNER_CODE_MINUTES: u64 = 10;
const OWNER_CODE_TRIES: u32 = 5;

#[derive(Serialize, Deserialize)]
struct OwnerCode {
    code: String,
    expires: u64,
    tries: u32,
}

pub struct Store {
    dir: PathBuf,
    pub peer_id: String,
    pub identity: Arc<Identity>,
    pub users: BTreeMap<String, User>,
    /// Held for the life of the process; two bots with one identity would fight.
    _lock: Option<fs::File>,
}

fn now_secs() -> u64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs())
}

pub fn is_peer_id(s: &str) -> bool {
    s.strip_prefix("chizchat-")
        .is_some_and(|h| h.len() == 16 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

impl Store {
    /// `exclusive` for the running bot; reading the invite does not need it.
    pub fn open(bot_dir: &Path, exclusive: bool) -> Result<Self> {
        let dir = bot_dir.join("data");
        fs::create_dir_all(&dir)?;
        let lock = if exclusive {
            let f = fs::File::create(dir.join("lock"))?;
            if f.try_lock().is_err() {
                bail!("this bot is already running");
            }
            Some(f)
        } else {
            None
        };
        let path = dir.join("identity.json");
        let mut saved = match read_json::<SavedIdentity>(&path)? {
            Some(i) if is_peer_id(&i.peer_id) => i,
            Some(_) => bail!("data/identity.json is damaged; restore it from a backup"),
            None => SavedIdentity { peer_id: format!("chizchat-{}", random_hex(8)), key: None },
        };
        let identity = match &saved.key {
            Some(secret) => Identity::from_secret(secret)
                .context("the key in data/identity.json is damaged; restore it from a backup")?,
            None => {
                let (identity, secret) = Identity::generate();
                saved.key = Some(secret);
                write_json(&path, &saved)?;
                identity
            }
        };
        let users = read_json(&dir.join("users.json"))?.unwrap_or_default();
        Ok(Self { dir, peer_id: saved.peer_id, identity: Arc::new(identity), users, _lock: lock })
    }

    /// `key` as sent with their request; they still have to prove it when the chat connects.
    pub fn add_user(&mut self, peer_id: &str, name: &str, key: Option<&str>) -> Result<()> {
        let key = key.filter(|k| is_key(k)).map(Into::into);
        self.users.insert(peer_id.into(), User { name: name.into(), last_seen: now_secs(), key, owner: false, notified: false, needs_staff: false });
        self.save_users()
    }

    pub fn set_key(&mut self, peer_id: &str, key: &str) -> Result<()> {
        match self.users.get_mut(peer_id) {
            Some(u) if u.key.as_deref() != Some(key) => u.key = Some(key.into()),
            _ => return Ok(()),
        }
        self.save_users()
    }

    pub fn set_notified(&mut self, peer_id: &str) -> Result<()> {
        if let Some(u) = self.users.get_mut(peer_id) {
            u.notified = true;
        }
        self.save_users()
    }

    /// Whether that changed anything.
    pub fn set_needs_staff(&mut self, peer_id: &str, on: bool) -> Result<bool> {
        match self.users.get_mut(peer_id) {
            Some(u) if u.needs_staff != on => u.needs_staff = on,
            _ => return Ok(false),
        }
        self.save_users()?;
        Ok(true)
    }

    pub fn set_owner(&mut self, peer_id: &str, owner: bool) -> Result<()> {
        self.users.get_mut(peer_id).with_context(|| format!("no user {peer_id}"))?.owner = owner;
        self.save_users()
    }

    pub fn is_owner(&self, peer_id: &str) -> bool {
        self.users.get(peer_id).is_some_and(|u| u.owner)
    }

    /// Also works while the bot runs: it reads the file when a code comes in.
    pub fn new_owner_code(&self) -> Result<String> {
        let code = random_hex(6);
        let saved = OwnerCode { code: code.clone(), expires: now_secs() + OWNER_CODE_MINUTES * 60, tries: 0 };
        write_json(&self.dir.join("owner-code.json"), &saved)?;
        Ok(code)
    }

    /// Uses the code up when it is right, or after too many wrong tries.
    pub fn take_owner_code(&self, given: &str) -> Result<bool> {
        let path = self.dir.join("owner-code.json");
        let Some(mut saved) = read_json::<OwnerCode>(&path)? else { return Ok(false) };
        saved.tries += 1;
        let live = saved.expires > now_secs() && saved.tries <= OWNER_CODE_TRIES;
        let right = live && given.trim().eq_ignore_ascii_case(&saved.code);
        if right || !live {
            fs::remove_file(&path)?;
        } else {
            write_json(&path, &saved)?;
        }
        Ok(right)
    }

    pub fn forget_key(&mut self, peer_id: &str) -> Result<()> {
        self.users.get_mut(peer_id).with_context(|| format!("no user {peer_id}"))?.key = None;
        self.save_users()
    }

    pub fn seen(&mut self, peer_id: &str) -> Result<()> {
        if let Some(u) = self.users.get_mut(peer_id) {
            u.last_seen = now_secs();
        }
        self.save_users()
    }

    fn save_users(&self) -> Result<()> {
        write_json(&self.dir.join("users.json"), &self.users)
    }

    /// The link ChizChat's Add Friend screen understands (src/utils/invite.ts).
    pub fn invite(&self, name: &str) -> String {
        let json = serde_json::json!({ "v": 1, "p": self.peer_id, "n": name, "k": self.identity.key });
        format!("chizchat://invite/{}", URL_SAFE_NO_PAD.encode(json.to_string()))
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(b) => Ok(Some(
            serde_json::from_slice(&b).with_context(|| format!("{} is damaged", path.display()))?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Written beside the target and renamed, so a crash never leaves half a file.
fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut f = options.open(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(value)?)?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_is_valid() {
        let c = Config::parse(include_str!("../template/bot.toml")).unwrap();
        assert_eq!(c.commands[0].words, ["bal", "balance"]);
    }

    #[test]
    fn examples_are_valid() {
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
        let mut found = 0;
        for entry in fs::read_dir(examples).unwrap() {
            let dir = entry.unwrap().path();
            if dir.is_dir() && dir.join("bot.toml").exists() {
                let c = Config::load(&dir).unwrap_or_else(|e| panic!("{}: {e:#}", dir.display()));
                assert!(dir.join(c.faq.unwrap().file).exists());
                found += 1;
            }
        }
        assert!(found >= 3);
    }

    #[test]
    fn rejects_mistakes() {
        for bad in [
            "name = ''",
            "name = 'x'\nnmae = 'y'",
            "name = 'x'\n[[command]]\nmatch = ['help']\nrun = ['a']",
            "name = 'x'\n[[command]]\nmatch = ['a', 'A']\nrun = ['a']",
            "name = 'x'\n[[command]]\nmatch = ['a']\nrun = []",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn owner_codes_work_once_and_not_for_guessers() {
        let dir = std::env::temp_dir().join(format!("chizbot-{}", random_hex(6)));
        let store = Store::open(&dir, false).unwrap();
        assert!(!store.take_owner_code("").unwrap());
        let code = store.new_owner_code().unwrap();
        assert!(!store.take_owner_code("nope").unwrap());
        assert!(store.take_owner_code(&format!(" {} ", code.to_uppercase())).unwrap());
        assert!(!store.take_owner_code(&code).unwrap(), "twice");
        let code = store.new_owner_code().unwrap();
        for _ in 0..OWNER_CODE_TRIES {
            assert!(!store.take_owner_code("nope").unwrap());
        }
        assert!(!store.take_owner_code(&code).unwrap(), "after too many tries");
        let mut expired = OwnerCode { code: "abc".into(), expires: now_secs() - 1, tries: 0 };
        write_json(&dir.join("data/owner-code.json"), &expired).unwrap();
        assert!(!store.take_owner_code("abc").unwrap(), "expired");
        expired.expires += 100;
        write_json(&dir.join("data/owner-code.json"), &expired).unwrap();
        assert!(store.take_owner_code("abc").unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn peer_ids() {
        assert!(is_peer_id("chizchat-0123456789abcdef"));
        for bad in ["chizchat-0123456789ABCDEF", "chizchat-012", "0123456789abcdef", ""] {
            assert!(!is_peer_id(bad));
        }
    }
}
