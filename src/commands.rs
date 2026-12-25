//! Turns a chat message into a reply: built-in help, or the developer's own script.

use std::{path::{Path, PathBuf}, process::Stdio, time::Duration};

use anyhow::{Context, Result, bail};
use serde_json::json;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, process::Command as Process, time::timeout};
use tracing::error;

use crate::{config::{Command, Config}, faq::{Faq, Found}};

/// Longest reply taken from a script.
const MAX_OUTPUT: u64 = 16 * 1024;

const UPDATE_FIRST: &str =
    "This needs a newer version of ChizChat, so I can be sure it is you. Please update the app and try again.";

#[derive(Debug)]
pub enum Action {
    Reply(String),
    Run { command: Command, word: String, args: String },
    /// Nothing matched, and there is an assistant.
    Ask,
    /// These entries of the FAQ may be what they mean.
    Suggest(Vec<usize>),
    /// Not in the FAQ either: a person has to answer.
    NoAnswer,
}

pub struct Routed {
    pub action: Action,
    /// For the log, when the FAQ decided.
    pub why: Option<String>,
}

impl From<Action> for Routed {
    fn from(action: Action) -> Self {
        Self { action, why: None }
    }
}

/// The first word picks the command, in any letter case; the rest is passed on.
pub fn route(config: &Config, faq: Option<&Faq>, text: &str, verified: bool) -> Routed {
    let text = text.trim();
    let (word, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let word = word.trim_start_matches('/').trim_end_matches(['?', '!', '.']).to_lowercase();
    if word == "help" {
        return Action::Reply(help(config, faq.is_some())).into();
    }
    let mut why = None;
    let action = match config.commands.iter().find(|c| c.words.contains(&word)) {
        Some(c) if c.verified_only && !verified => Action::Reply(UPDATE_FIRST.into()),
        Some(c) => Action::Run { command: c.clone(), word, args: args.trim().into() },
        None => match faq.map(|f| {
            let m = f.find(text);
            why = Some(m.why);
            (f, m.found)
        }) {
            // Approved, instant and free, so it comes before the assistant.
            Some((f, Found::Answer(i))) => Action::Reply(f.entries[i].answer.clone()),
            Some((f, Found::Likely(i))) if f.entries[i].is_small_talk() => Action::Reply(f.entries[i].answer.clone()),
            Some((f, Found::Likely(i))) => Action::Reply(format!("{}\n\n{}", f.entries[i].question(), f.entries[i].answer)),
            _ if config.ai.is_some() => Action::Ask,
            Some((_, Found::Suggest(list))) => Action::Suggest(list),
            // "👍" needs no answer from anyone.
            Some(_) if text.chars().any(char::is_alphanumeric) => Action::NoAnswer,
            _ => Action::Reply(config.fallback.clone()),
        },
    };
    Routed { action, why }
}

fn help(config: &Config, faq: bool) -> String {
    let mut out = String::from("Here is what I can do:");
    for c in &config.commands {
        out += &format!("\n• {}", c.words.join(" or "));
        if !c.description.is_empty() {
            out += &format!(" - {}", c.description);
        }
    }
    out += "\n• help - Show this list";
    if faq || config.ai.is_some() {
        out += "\nOr just ask me a question.";
    }
    out
}

pub struct Request {
    pub user_id: String,
    pub user_name: String,
    pub text: String,
    pub verified: bool,
}

pub const SORRY: &str = "Sorry, something went wrong on our side. Please try again later.";

/// Run the script and return its reply. Failures are logged here; the user sees a short apology.
pub async fn reply(dir: PathBuf, command: Command, word: String, args: String, req: Request) -> String {
    run(&dir, &command, &word, &args, &req).await.unwrap_or_else(|e| {
        error!("command {word:?} failed: {e:#}");
        SORRY.into()
    })
}

pub async fn run(dir: &Path, command: &Command, word: &str, args: &str, req: &Request) -> Result<String> {
    let input = json!({
        "command": word,
        "args": args,
        "text": req.text,
        // What "verified" does and does not mean: see docs/security.md.
        "user": { "id": req.user_id, "name": req.user_name, "verified": req.verified },
    });
    let limit = Duration::from_secs(command.timeout_seconds);
    match timeout(limit, execute(dir, &command.run, input.to_string())).await {
        Ok(r) => r,
        Err(_) => bail!("took longer than {limit:?}"),
    }
}

async fn execute(dir: &Path, run: &[String], input: String) -> Result<String> {
    let mut child = Process::new(&run[0])
        .args(&run[1..])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true) // on timeout the future is dropped, and the script with it
        .spawn()
        .with_context(|| format!("cannot start {:?}", run[0]))?;
    let mut stdin = child.stdin.take().context("stdin")?;
    let stdout = child.stdout.take().context("stdout")?;
    let stderr = child.stderr.take().context("stderr")?;
    let write = async move {
        // A script that ignores its input closes the pipe early; that is fine.
        let _ = stdin.write_all(input.as_bytes()).await;
    };
    let read = |pipe: Box<dyn tokio::io::AsyncRead + Unpin + Send>| async move {
        let mut buf = Vec::new();
        pipe.take(MAX_OUTPUT).read_to_end(&mut buf).await.map(|_| buf)
    };
    let (_, out, err) = tokio::join!(write, read(Box::new(stdout)), read(Box::new(stderr)));
    let (out, err) = (out?, err?);
    let status = child.wait().await?;
    if !status.success() {
        bail!("{status}: {}", String::from_utf8_lossy(&err).trim());
    }
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config::parse(include_str!("../template/bot.toml")).unwrap()
    }

    fn command(run: &[&str]) -> Command {
        Command {
            words: vec!["x".into()],
            description: String::new(),
            run: run.iter().map(|s| s.to_string()).collect(),
            timeout_seconds: 1,
            verified_only: false,
        }
    }

    async fn answer(run_: &[&str], text: &str) -> String {
        let req = Request { user_id: "id".into(), user_name: "Ana".into(), text: text.into(), verified: false };
        reply(".".into(), command(run_), "x".into(), text.into(), req).await
    }

    #[test]
    fn routing() {
        for text in ["Bal", "balance", " BALANCE savings ", "/bal", "balance?"] {
            assert!(matches!(route(&config(), None, text, true).action, Action::Run { .. }), "{text}");
        }
        let Action::Run { args, .. } = route(&config(), None, "bal  My Savings", true).action else { panic!() };
        assert_eq!(args, "My Savings");
        let Action::Reply(help) = route(&config(), None, "HELP", true).action else { panic!() };
        assert!(help.contains("bal or balance"));
        for text in ["what", "", "balances"] {
            let Action::Reply(r) = route(&config(), None, text, true).action else { panic!("{text}") };
            assert_eq!(r, config().fallback);
        }
    }

    #[test]
    fn verified_only_commands() {
        let mut config = config();
        config.commands[0].verified_only = true;
        assert!(matches!(route(&config, None, "bal", true).action, Action::Run { .. }));
        assert!(matches!(route(&config, None, "bal", false).action, Action::Reply(r) if r == UPDATE_FIRST));
    }

    #[tokio::test]
    async fn user_text_is_only_ever_data() {
        let text = "$(touch pwned); `id` \"'";
        let out = answer(&["cat"], text).await;
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["args"], text);
        assert_eq!(v["user"]["verified"], false);
    }

    #[tokio::test]
    async fn failures_do_not_leak_to_the_user() {
        for run_ in [&["sh", "-c", "echo secret >&2; exit 3"][..], &["sleep", "5"], &["no-such-program"]] {
            let out = answer(run_, "").await;
            assert!(out.starts_with("Sorry") && !out.contains("secret"), "{out}");
        }
        // A script that never reads its input still works.
        assert_eq!(answer(&["echo", "ok"], &"x".repeat(200_000)).await, "ok");
    }
}
