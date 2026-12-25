mod assistant;
mod bot;
mod commands;
mod config;
mod crypto;
mod faq;
mod history;
mod identity;
mod meaning;
mod net;
mod peer;
mod picture;
mod relay;
mod wire;

use std::{env, fs, path::{Path, PathBuf}, time::Duration};

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use tokio::{sync::mpsc, time::{MissedTickBehavior, interval}};
use tracing::info;
use webrtc::ice_transport::ice_server::RTCIceServer;

use crate::{bot::Bot, config::{Config, Store}, net::Net, peer::PeerFactory};

/// The same for every ChizChat install; peers with another app id never meet.
const APP_ID: &str = "chizchat-p2p";

#[derive(Parser)]
#[command(version, about = "Self-hosted bot server for ChizChat")]
struct Cli {
    /// Folder holding bot.toml, your scripts and the bot's data
    #[arg(long, global = true, default_value = ".")]
    dir: PathBuf,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new bot: bot.toml and a sample command
    Init,
    /// Show the invite link people use to add the bot
    Invite,
    /// Save the invite as a QR code picture, to print or put on a website
    Qr {
        #[arg(default_value = "invite-qr.png")]
        file: PathBuf,
    },
    /// Make a one-time code that lets someone read and answer the bot's chats in ChizChat
    OwnerCode,
    /// List the bot's owners
    Owners,
    /// Take the owner rights away from someone (stop the bot first)
    RemoveOwner { user: String },
    /// Forget a user's key, for someone who restored ChizChat without it (stop the bot first)
    ForgetKey {
        /// Their ChizChat ID, as shown in the log
        user: String,
    },
    /// Download the model (135 MB, once) that lets the FAQ understand other wordings
    GetModel,
    /// Try a question on the FAQ file, without ChizChat
    Ask { question: String },
    /// Check bot.toml, faq.md and the commands without starting the bot
    Check,
    /// Run the bot
    Run,
}

/// To the terminal, and for a running bot also to data/logs, one file a day.
fn start_log(bot_dir: Option<&Path>) -> Result<()> {
    use tracing_subscriber::{EnvFilter, fmt, prelude::*};
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| "chizchat_bot=info,webrtc=off,error".into());
    let file = match bot_dir {
        Some(dir) => {
            let logs = dir.join("data/logs");
            std::fs::create_dir_all(&logs)?;
            // Names of customers are in there.
            #[cfg(unix)]
            std::fs::set_permissions(&logs, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
            let files = tracing_appender::rolling::Builder::new()
                .rotation(tracing_appender::rolling::Rotation::DAILY)
                .filename_prefix("bot").filename_suffix("log").max_log_files(LOG_DAYS).build(&logs)?;
            Some(fmt::layer().with_target(false).with_ansi(false).with_writer(files))
        }
        None => None,
    };
    tracing_subscriber::registry().with(filter).with(fmt::layer().with_target(false)).with(file).init();
    Ok(())
}

const LOG_DAYS: usize = 14;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    start_log(matches!(cli.command, Cmd::Run).then_some(cli.dir.as_path()))?;
    match cli.command {
        Cmd::Init => init(&cli.dir),
        Cmd::Invite => {
            let config = Config::load(&cli.dir)?;
            print_invite(&Store::open(&cli.dir, false)?.invite(&config.name))
        }
        Cmd::Qr { file } => {
            let config = Config::load(&cli.dir)?;
            picture::save_qr(&Store::open(&cli.dir, false)?.invite(&config.name), &file)?;
            println!("Saved {}. People scan it in ChizChat: Add Friend > Scan a code.", file.display());
            Ok(())
        }
        Cmd::OwnerCode => {
            let code = Store::open(&cli.dir, false)?.new_owner_code()?;
            println!("Within {} minutes, send this to the bot in ChizChat:\n\n/owner {code}\n", config::OWNER_CODE_MINUTES);
            println!("Whoever sends it can read everyone's chats with the bot. It works once.");
            Ok(())
        }
        Cmd::Owners => {
            let store = Store::open(&cli.dir, false)?;
            for (id, u) in store.users.iter().filter(|(_, u)| u.owner) {
                println!("{id}  {}", u.name);
            }
            Ok(())
        }
        Cmd::RemoveOwner { user } => {
            Store::open(&cli.dir, true)?.set_owner(&user, false)?;
            println!("Done. {user} is a normal user again.");
            Ok(())
        }
        Cmd::ForgetKey { user } => {
            Store::open(&cli.dir, true)?.forget_key(&user)?;
            println!("Done. The next key {user} connects with will be remembered.");
            Ok(())
        }
        Cmd::GetModel => meaning::install(&cli.dir.join("model")).await,
        Cmd::Ask { question } => {
            let config = Config::load(&cli.dir)?;
            let Some(faq) = &config.faq else { anyhow::bail!("bot.toml has no [faq] section") };
            let faq = faq::Faq::load(&cli.dir.join(&faq.file), &cli.dir.join("model"))?;
            let found = faq.find(&question);
            println!("The bot {}.\n", found.why);
            match found.found {
                faq::Found::Answer(i) => println!("Answer to \"{}\":\n{}", faq.entries[i].question(), faq.entries[i].answer),
                faq::Found::Likely(i) => println!("Likely \"{}\":\n{}", faq.entries[i].question(), faq.entries[i].answer),
                faq::Found::Suggest(list) => {
                    println!("Not sure. Did you mean:");
                    list.iter().for_each(|i| println!("- {}", faq.entries[*i].question()));
                }
                faq::Found::Nothing => println!("No answer found."),
            }
            Ok(())
        }
        Cmd::Check => check(&cli.dir),
        Cmd::Run => run(cli.dir).await,
    }
}

fn check(dir: &Path) -> Result<()> {
    let config = Config::load(dir)?;
    if let Some(faq) = &config.faq {
        faq::Faq::read(&dir.join(&faq.file))?;
    }
    for c in &config.commands {
        let program = &c.run[0];
        if !program_found(dir, program) {
            eprintln!("warning: command {:?}: {program:?} not found", c.words.join(" or "));
        }
    }
    println!("{} is ready", config.name);
    Ok(())
}

/// A program with a path is looked for in the bot's folder; a bare name on PATH.
fn program_found(dir: &Path, program: &str) -> bool {
    let path = Path::new(program);
    if path.is_absolute() || path.components().count() > 1 {
        return file_exists(&dir.join(path));
    }
    env::var_os("PATH").is_some_and(|paths| env::split_paths(&paths).any(|p| file_exists(&p.join(program))))
}

fn file_exists(path: &Path) -> bool {
    if path.is_file() {
        return true;
    }
    #[cfg(windows)]
    {
        let exts = env::var_os("PATHEXT").unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
        return exts.to_string_lossy().split(';').any(|ext| {
            let mut with_ext = path.as_os_str().to_os_string();
            with_ext.push(ext.trim());
            Path::new(&with_ext).is_file()
        });
    }
    #[cfg(not(windows))]
    false
}

fn init(dir: &Path) -> Result<()> {
    let files = [
        ("bot.toml", include_str!("../template/bot.toml")),
        ("faq.md", include_str!("../template/faq.md")),
        ("scripts/balance.py", include_str!("../template/scripts/balance.py")),
    ];
    if let Some((name, _)) = files.iter().find(|(name, _)| dir.join(name).exists()) {
        bail!("{} already exists", dir.join(name).display());
    }
    fs::create_dir_all(dir.join("scripts"))?;
    for (name, text) in files {
        fs::write(dir.join(name), text)?;
        println!("created {}", dir.join(name).display());
    }
    println!("\nEdit bot.toml, then start the bot with: chizchat-bot --dir {} run", dir.display());
    Ok(())
}

fn print_invite(link: &str) -> Result<()> {
    let code = qrcode::QrCode::new(link).map_err(|e| anyhow::anyhow!("invite QR: {e}"))?;
    println!("{}", code.render::<qrcode::render::unicode::Dense1x2>().build());
    println!("In ChizChat: Add Friend > Paste invite, and paste this:\n\n{link}\n");
    Ok(())
}

async fn run(dir: PathBuf) -> Result<()> {
    let config = Config::load(&dir)?;
    let store = Store::open(&dir, true)?;
    print_invite(&store.invite(&config.name))?;
    info!("{} is starting, {} user(s)", config.name, store.users.len());

    let (relay_tx, relay_cmds) = mpsc::unbounded_channel();
    let (relay_out, mut relay_rx) = mpsc::unbounded_channel();
    let presence = crypto::presence_key(&store.peer_id);
    let mut relay = tokio::spawn(relay::run(config.relay.clone(), presence, relay_cmds, relay_out));

    let ice = config.ice.iter().map(|s| RTCIceServer {
        urls: s.urls.clone(),
        username: s.username.clone(),
        credential: s.credential.clone(),
    }).collect();
    let (peer_tx, mut peer_rx) = mpsc::channel(1024);
    let net = Net::new(APP_ID, store.identity.clone(), relay_tx, PeerFactory::new(ice, peer_tx));
    let (reply_tx, mut reply_rx) = mpsc::unbounded_channel();
    let mut bot = Bot::new(dir, config, store, net, reply_tx)?;
    bot.check().await?;

    let mut tick = interval(Duration::from_millis(200));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            // Better to stop, and be restarted, than to look alive while nobody can reach it.
            end = &mut relay => anyhow::bail!("the relay connection stopped working: {end:?}"),
            _ = tick.tick() => bot.tick(),
            Some(msg) = relay_rx.recv() => bot.net.on_relay(msg),
            Some((id, event)) = peer_rx.recv() => bot.net.on_peer(id, event),
            Some(reply) = reply_rx.recv() => bot.on_reply(reply),
        }
        bot.pump();
    }
    info!("stopping");
    bot.shutdown();
    // Time for the goodbyes to go out.
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}
