//! One WebRTC connection. The bot only ever answers offers (see `net::new_self_id`), so this
//! takes an offer, sends back an answer and candidates, and then carries data.

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use bytes::Bytes;
use tokio::{sync::mpsc, time::{Instant, sleep_until}};
use tracing::debug;
use webrtc::{
    api::{API, APIBuilder},
    data_channel::RTCDataChannel,
    ice_transport::{ice_candidate::RTCIceCandidateInit, ice_server::RTCIceServer},
    peer_connection::{
        RTCPeerConnection, configuration::RTCConfiguration,
        peer_connection_state::RTCPeerConnectionState,
        sdp::session_description::RTCSessionDescription,
    },
};

/// Trystero gives up on an unanswered or unconnected offer after 23 s.
const CONNECT_LIMIT: Duration = Duration::from_secs(23);
/// How long a connection may stay "disconnected" (a brief network drop) before it is closed.
const DOWN_LIMIT: Duration = Duration::from_secs(15);
const FAR: Duration = Duration::from_secs(86_400 * 365);

pub enum PeerCmd {
    Candidate(String),
    Send(Vec<u8>),
    Close,
}

#[derive(Debug)]
pub enum PeerEvent {
    Answer(String),
    /// JSON of an RTCIceCandidateInit.
    Candidate(String),
    Open,
    Data(Bytes),
    /// The network path dropped (true) or came back (false).
    Down(bool),
    Closed,
}

pub type EventSender = mpsc::Sender<(u64, PeerEvent)>;

pub struct PeerFactory {
    api: Arc<API>,
    ice: Vec<RTCIceServer>,
    events: EventSender,
}

enum Internal {
    Channel(Arc<RTCDataChannel>),
    ChannelOpen,
    ChannelClosed,
    State(RTCPeerConnectionState),
}

impl PeerFactory {
    pub fn new(ice: Vec<RTCIceServer>, events: EventSender) -> Self {
        Self { api: Arc::new(APIBuilder::new().build()), ice, events }
    }

    /// Start answering an offer. Always ends with `PeerEvent::Closed`.
    pub fn answer(&self, id: u64, offer: String) -> mpsc::UnboundedSender<PeerCmd> {
        let (tx, rx) = mpsc::unbounded_channel();
        let (api, ice, events) = (self.api.clone(), self.ice.clone(), self.events.clone());
        tokio::spawn(async move {
            let config = RTCConfiguration { ice_servers: ice, ..Default::default() };
            match api.new_peer_connection(config).await {
                Ok(pc) => {
                    let pc = Arc::new(pc);
                    if let Err(e) = drive(&pc, id, offer, rx, &events).await {
                        debug!("connection {id}: {e:#}");
                    }
                    let _ = pc.close().await;
                }
                Err(e) => debug!("connection {id}: {e}"),
            }
            let _ = events.send((id, PeerEvent::Closed)).await;
        });
        tx
    }
}

async fn drive(
    pc: &Arc<RTCPeerConnection>,
    id: u64,
    offer: String,
    mut cmds: mpsc::UnboundedReceiver<PeerCmd>,
    events: &EventSender,
) -> Result<()> {
    let (itx, mut irx) = mpsc::unbounded_channel();

    let tx = itx.clone();
    pc.on_peer_connection_state_change(Box::new(move |s| {
        let _ = tx.send(Internal::State(s));
        Box::pin(async {})
    }));

    let ev = events.clone();
    pc.on_ice_candidate(Box::new(move |c| {
        let ev = ev.clone();
        Box::pin(async move {
            let Some(init) = c.and_then(|c| c.to_json().ok()) else { return };
            if let Ok(json) = serde_json::to_string(&init) {
                let _ = ev.send((id, PeerEvent::Candidate(json))).await;
            }
        })
    }));

    let ev = events.clone();
    let tx = itx;
    pc.on_data_channel(Box::new(move |dc| {
        let _ = tx.send(Internal::Channel(dc.clone()));
        let t = tx.clone();
        dc.on_open(Box::new(move || {
            let _ = t.send(Internal::ChannelOpen);
            Box::pin(async {})
        }));
        let t = tx.clone();
        dc.on_close(Box::new(move || {
            let _ = t.send(Internal::ChannelClosed);
            Box::pin(async {})
        }));
        let ev = ev.clone();
        dc.on_message(Box::new(move |msg| {
            let ev = ev.clone();
            // The bounded queue slows a flooding peer down instead of filling memory.
            Box::pin(async move {
                let _ = ev.send((id, PeerEvent::Data(msg.data))).await;
            })
        }));
        Box::pin(async {})
    }));

    pc.set_remote_description(RTCSessionDescription::offer(offer)?).await?;
    let answer = pc.create_answer(None).await?;
    pc.set_local_description(answer).await?;
    let local = pc.local_description().await.context("no local description")?;
    events.send((id, PeerEvent::Answer(local.sdp))).await?;

    let mut channel: Option<Arc<RTCDataChannel>> = None;
    let mut deadline = Instant::now() + CONNECT_LIMIT;
    let mut open = false;
    let mut down = false;
    loop {
        tokio::select! {
            _ = sleep_until(deadline) => anyhow::bail!("timed out (connected before: {open})"),
            cmd = cmds.recv() => match cmd {
                None | Some(PeerCmd::Close) => return Ok(()),
                Some(PeerCmd::Candidate(json)) => {
                    // One unusable candidate (an unresolvable .local name) must not end it.
                    if let Ok(init) = serde_json::from_str::<RTCIceCandidateInit>(&json)
                        && let Err(e) = pc.add_ice_candidate(init).await
                    {
                        debug!("connection {id}: candidate skipped: {e}");
                    }
                }
                Some(PeerCmd::Send(data)) => {
                    let dc = channel.as_ref().context("send before open")?;
                    dc.send(&Bytes::from(data)).await?;
                }
            },
            Some(ev) = irx.recv() => match ev {
                Internal::Channel(dc) => channel = Some(dc),
                Internal::ChannelOpen => {
                    open = true;
                    if !down { deadline = Instant::now() + FAR; }
                    events.send((id, PeerEvent::Open)).await?;
                }
                Internal::ChannelClosed => return Ok(()),
                Internal::State(s) => match s {
                    RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed => return Ok(()),
                    RTCPeerConnectionState::Disconnected if !down => {
                        down = true;
                        deadline = deadline.min(Instant::now() + DOWN_LIMIT);
                        events.send((id, PeerEvent::Down(true))).await?;
                    }
                    RTCPeerConnectionState::Connected if down => {
                        down = false;
                        deadline = Instant::now() + if open { FAR } else { CONNECT_LIMIT };
                        events.send((id, PeerEvent::Down(false))).await?;
                    }
                    _ => {}
                }
            }
        }
    }
}
