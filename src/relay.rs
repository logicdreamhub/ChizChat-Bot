//! Connection to ChizChat's signaling relay (ops/vps/signal in the ChizChat repo).
//!
//! The relay passes frames between sockets subscribed to the same topic and stores nothing.
//! This task keeps one socket open, and re-subscribes everything after a reconnect.

use std::{collections::{BTreeSet, VecDeque}, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{sync::mpsc, time::{Instant, sleep, timeout}};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tracing::{debug, info, warn};

const PING_EVERY: Duration = Duration::from_secs(20);
const SILENCE_LIMIT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RETRY_MIN: Duration = Duration::from_millis(500);
const RETRY_MAX: Duration = Duration::from_secs(15);
/// Frames held while disconnected; past this the oldest go (announces repeat anyway).
const MAX_QUEUED: usize = 500;

#[derive(Debug)]
pub enum RelayCmd {
    Subscribe(String),
    Unsubscribe(String),
    Publish(String, String),
}

#[derive(Debug)]
pub struct RelayMsg {
    pub topic: String,
    pub body: String,
}

#[derive(Default)]
struct State {
    topics: BTreeSet<String>,
    queue: VecDeque<String>,
}

impl State {
    /// Record a command, and return the frame to send for it if connected.
    fn apply(&mut self, cmd: RelayCmd) -> String {
        match cmd {
            RelayCmd::Subscribe(t) => {
                let frame = json!(["sub", t]).to_string();
                self.topics.insert(t);
                frame
            }
            RelayCmd::Unsubscribe(t) => {
                self.topics.remove(&t);
                json!(["unsub", t]).to_string()
            }
            RelayCmd::Publish(t, m) => json!(["pub", t, m]).to_string(),
        }
    }
}

/// The build holds two TLS libraries, ours and the AI SDK's, and rustls panics on the first secure
/// connection unless told which to use.
fn choose_tls() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

/// Runs until the command side is dropped. `presence_key` shows the bot as online.
pub async fn run(
    url: String,
    presence_key: String,
    mut cmds: mpsc::UnboundedReceiver<RelayCmd>,
    out: mpsc::UnboundedSender<RelayMsg>,
) {
    choose_tls();
    let mut state = State::default();
    let mut retry = RETRY_MIN;
    loop {
        match timeout(CONNECT_TIMEOUT, connect_async(&url)).await {
            Ok(Ok((ws, _))) => {
                info!("relay connected");
                let started = Instant::now();
                if session(ws, &presence_key, &mut state, &mut cmds, &out).await {
                    return;
                }
                // Only a connection that lasted resets the backoff, so a relay that accepts
                // and drops us at once is not hammered.
                if started.elapsed() > Duration::from_secs(30) {
                    retry = RETRY_MIN;
                }
                warn!("relay connection lost, reconnecting");
            }
            Ok(Err(e)) => warn!("relay connect failed: {e}"),
            Err(_) => warn!("relay connect timed out"),
        }
        let pause = sleep(retry.mul_f64(rand::random_range(0.5..1.0)));
        retry = (retry * 2).min(RETRY_MAX);
        tokio::pin!(pause);
        loop {
            tokio::select! {
                _ = &mut pause => break,
                cmd = cmds.recv() => match cmd {
                    None => return,
                    Some(cmd) => {
                        let is_publish = matches!(cmd, RelayCmd::Publish(..));
                        let frame = state.apply(cmd);
                        if is_publish {
                            state.queue.push_back(frame);
                            if state.queue.len() > MAX_QUEUED { state.queue.pop_front(); }
                        }
                    }
                }
            }
        }
    }
}

/// One socket's life. True when the bot is shutting down.
async fn session<S>(
    ws: S,
    presence_key: &str,
    state: &mut State,
    cmds: &mut mpsc::UnboundedReceiver<RelayCmd>,
    out: &mpsc::UnboundedSender<RelayMsg>,
) -> bool
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + Unpin,
{
    let (mut tx, mut rx) = ws.split();
    let mut hello = vec![json!(["hello", presence_key]).to_string()];
    hello.extend(state.topics.iter().map(|t| json!(["sub", t]).to_string()));
    hello.extend(state.queue.drain(..));
    for frame in hello {
        if tx.send(Message::text(frame)).await.is_err() {
            return false;
        }
    }
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut last_heard = Instant::now();
    loop {
        tokio::select! {
            cmd = cmds.recv() => {
                let Some(cmd) = cmd else {
                    let _ = tx.close().await;
                    return true;
                };
                if tx.send(Message::text(state.apply(cmd))).await.is_err() { return false; }
            }
            _ = ping.tick() => {
                if tx.send(Message::text(r#"["ping"]"#)).await.is_err() { return false; }
            }
            _ = tokio::time::sleep_until(last_heard + SILENCE_LIMIT) => {
                warn!("relay stopped answering");
                return false;
            }
            msg = rx.next() => {
                let Some(Ok(msg)) = msg else { return false };
                last_heard = Instant::now();
                let Message::Text(text) = msg else { continue };
                let Ok(Value::Array(frame)) = serde_json::from_str(&text) else { continue };
                if let [Value::String(op), Value::String(topic), Value::String(body)] = &frame[..]
                    && op == "msg"
                {
                    let _ = out.send(RelayMsg { topic: topic.clone(), body: body.clone() });
                } else {
                    debug!("relay: {text}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn secure_relay_urls_do_not_panic() {
        // Nothing speaks TLS there, so it has to fail with an error; it used to panic.
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("wss://{}", server.local_addr().unwrap());
        tokio::spawn(async move { while let Ok((s, _)) = server.accept().await { drop(s) } });
        let (_cmds, cmds) = mpsc::unbounded_channel();
        let (out, _out) = mpsc::unbounded_channel();
        let task = tokio::spawn(run(url, "k".into(), cmds, out));
        sleep(Duration::from_millis(400)).await;
        assert!(!task.is_finished(), "still retrying");
        task.abort();
    }
}
