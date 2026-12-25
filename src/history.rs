//! What was said, one file per user in data/history/, so the bot's owners can read it in ChizChat.

use std::{
    collections::HashMap, fs, io::{BufRead, BufReader, Write},
    path::{Path, PathBuf}, time::Duration,
};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::config::is_peer_id;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum From {
    User,
    Bot,
    /// A person, writing through the bot.
    Staff,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    /// Unix milliseconds.
    pub at: u64,
    pub from: From,
    pub text: String,
}

pub struct History {
    dir: PathBuf,
    enabled: bool,
    last: HashMap<String, Item>,
}

impl History {
    /// Drops what is older than `keep_days`. Zero keeps nothing.
    pub fn open(bot_dir: &Path, keep_days: u32, now: u64) -> Result<Self> {
        let dir = bot_dir.join("data/history");
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        let oldest = now.saturating_sub(Duration::from_secs(keep_days as u64 * 86_400).as_millis() as u64);
        let mut last = HashMap::new();
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let Some(user) = path.file_stem().and_then(|s| s.to_str()).filter(|u| is_peer_id(u)) else { continue };
            let items = read(&path)?;
            let kept: Vec<_> = items.iter().filter(|i| keep_days > 0 && i.at >= oldest).cloned().collect();
            if kept.is_empty() {
                fs::remove_file(&path)?;
                continue;
            }
            if kept.len() < items.len() {
                let tmp = path.with_extension("tmp");
                let mut f = private(&tmp, false)?;
                for item in &kept {
                    writeln!(f, "{}", serde_json::to_string(item)?)?;
                }
                f.sync_all()?;
                fs::rename(&tmp, &path)?;
            }
            last.insert(user.to_string(), kept[kept.len() - 1].clone());
        }
        Ok(Self { dir, enabled: keep_days > 0, last })
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn add(&mut self, user: &str, item: &Item) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        let mut f = private(&self.path(user), true)?;
        f.write_all(format!("{}\n", serde_json::to_string(item)?).as_bytes())?;
        self.last.insert(user.into(), item.clone());
        Ok(())
    }

    /// Up to `limit` items, oldest first, from before the item with id `before` (or the newest).
    /// The flag says whether there are older ones.
    pub fn page(&self, user: &str, before: Option<&str>, limit: usize) -> Result<(Vec<Item>, bool)> {
        let mut items = read(&self.path(user))?;
        if let Some(at) = before.and_then(|id| items.iter().position(|i| i.id == id)) {
            items.truncate(at);
        }
        let start = items.len().saturating_sub(limit);
        Ok((items.split_off(start), start > 0))
    }

    pub fn last(&self, user: &str) -> Option<&Item> {
        self.last.get(user)
    }

    fn path(&self, user: &str) -> PathBuf {
        debug_assert!(is_peer_id(user));
        self.dir.join(format!("{user}.jsonl"))
    }
}

fn private(path: &Path, append: bool) -> Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.create(true).append(append).write(!append).truncate(!append);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    Ok(options.open(path)?)
}

fn read(path: &Path) -> Result<Vec<Item>> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    // A line cut short by a crash is skipped; the rest is still good.
    Ok(BufReader::new(file).split(b'\n').map_while(Result::ok)
        .filter_map(|l| serde_json::from_slice(&l).ok()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "chizchat-0123456789abcdef";
    const DAY: u64 = 86_400_000;

    fn item(n: u64) -> Item {
        Item { id: format!("m{n}"), at: n * DAY, from: From::User, text: format!("line\n{n}") }
    }

    #[test]
    fn pages_prunes_and_survives_a_cut_line() {
        let dir = std::env::temp_dir().join(format!("chizbot-{}", crate::crypto::random_hex(6)));
        let mut h = History::open(&dir, 30, 0).unwrap();
        for n in 1..=5 {
            h.add(USER, &item(n)).unwrap();
        }
        assert_eq!(h.page(USER, None, 2).unwrap(), (vec![item(4), item(5)], true));
        assert_eq!(h.page(USER, Some("m4"), 9).unwrap(), (vec![item(1), item(2), item(3)], false));
        assert_eq!(h.last(USER), Some(&item(5)));

        let file = dir.join(format!("data/history/{USER}.jsonl"));
        private(&file, true).unwrap().write_all(b"{\"id\":\"cut").unwrap();
        let h = History::open(&dir, 30, 33 * DAY).unwrap();
        assert_eq!(h.page(USER, None, 9).unwrap().0, vec![item(3), item(4), item(5)]);
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);

        let mut h = History::open(&dir, 0, 33 * DAY).unwrap();
        h.add(USER, &item(40)).unwrap();
        assert!(h.page(USER, None, 9).unwrap().0.is_empty() && !file.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
