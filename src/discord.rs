//! Discord REST + gateway worker.
//!
//! One background thread runs a small single-threaded Tokio runtime. It owns
//! the websocket, answers heartbeats, sends presence updates and makes REST
//! calls. The UI talks to it with `Command` messages and receives `Event`s.

use crate::config::{active_game, now_ms, GameRule, TokenKind};
use eframe::egui;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::mpsc::Sender;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

const API_BASE: &str = "https://discord.com/api/v10";
const GATEWAY_URL: &str = "wss://gateway.discord.gg/?v=10&encoding=json";
const USER_AGENT: &str = "Azure/0.1.0 (Windows 11; lightweight Discord client)";

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

// ---------------------------------------------------------------------------
// Data shown in the UI
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Author {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub global_name: Option<String>,
    #[serde(default)]
    pub bot: Option<bool>,
}

impl Author {
    pub fn display_name(&self) -> &str {
        if let Some(name) = self.global_name.as_deref() {
            if !name.trim().is_empty() {
                return name;
            }
        }
        if !self.username.is_empty() {
            &self.username
        } else {
            "Unknown"
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct DiscordUser {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub global_name: Option<String>,
}

impl DiscordUser {
    pub fn display_name(&self) -> &str {
        if let Some(name) = self.global_name.as_deref() {
            if !name.trim().is_empty() {
                return name;
            }
        }
        if !self.username.is_empty() {
            &self.username
        } else {
            "Unknown"
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Guild {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Channel {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub position: Option<i32>,
    #[serde(default)]
    pub topic: Option<String>,
}

impl Channel {
    /// Text and announcement channels (the ones that hold normal messages).
    pub fn is_text(&self) -> bool {
        matches!(self.kind, 0 | 5)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Attachment {
    #[serde(default)]
    pub filename: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Message {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub channel_id: String,
    #[serde(default)]
    pub guild_id: Option<String>,
    #[serde(default)]
    pub author: Author,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub edited_timestamp: Option<String>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub mentions: Vec<Author>,
    #[serde(default)]
    pub referenced_message: Option<Box<Message>>,
    #[serde(default, rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub webhook_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionStatus {
    Offline,
    Connecting,
    Connected,
    Reconnecting { attempt: u32, reason: String },
}

// ---------------------------------------------------------------------------
// UI <-> worker messages
// ---------------------------------------------------------------------------

pub enum Command {
    Login { token: String, kind: TokenKind },
    Logout,
    LoadGuild { guild_id: String },
    LoadChannel { channel_id: String },
    SendMessage { channel_id: String, content: String },
    SetPresenceConfig { enabled: bool, rules: Vec<GameRule> },
    RunningApps(Vec<String>),
}

pub enum Event {
    Connection(ConnectionStatus),
    AuthFailed(String),
    Ready { user: DiscordUser, kind: TokenKind },
    GuildsLoaded(Vec<Guild>),
    ChannelsLoaded { guild_id: String, channels: Vec<Channel> },
    MessagesLoaded { channel_id: String, messages: Vec<Message> },
    MessageCreate(Message),
    MessageUpdate(Message),
    MessageDelete { id: String, channel_id: String },
    MessageSent(Message),
    SendFailed { message: String },
    ActivePresence(Option<String>),
    Notice(String),
    Error(String),
    LoggedOut,
}

// ---------------------------------------------------------------------------
// Worker startup
// ---------------------------------------------------------------------------

struct Emit {
    tx: Sender<Event>,
    ctx: egui::Context,
}

impl Emit {
    fn send(&self, event: Event) {
        if self.tx.send(event).is_ok() {
            self.ctx.request_repaint();
        }
    }
}

pub fn spawn_worker(ctx: egui::Context) -> (UnboundedSender<Command>, std::sync::mpsc::Receiver<Event>) {
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (evt_tx, evt_rx) = std::sync::mpsc::channel();

    let thread_ctx = ctx.clone();
    let _ = std::thread::Builder::new()
        .name("azure-network".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(err) => {
                    let _ = evt_tx.send(Event::AuthFailed(format!("Could not start the network thread: {err}")));
                    thread_ctx.request_repaint();
                    return;
                }
            };
            runtime.block_on(async move {
                let emit = Emit { tx: evt_tx.clone(), ctx: thread_ctx };
                let client = reqwest::Client::builder()
                    .user_agent(USER_AGENT)
                    .connect_timeout(Duration::from_secs(12))
                    .timeout(Duration::from_secs(30))
                    .build();
                match client {
                    Ok(client) => Worker::new(client, emit).run(cmd_rx).await,
                    Err(err) => emit.send(Event::AuthFailed(format!("Could not start the network client: {err}"))),
                }
            });
        });

    (cmd_tx, evt_rx)
}

// ---------------------------------------------------------------------------
// Worker internals
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Session {
    token: String,
    kind: TokenKind,
}

enum Flow {
    Reconnect { reason: String },
    IntentsFallback,
    Relogin(Session),
    AuthFailed(String),
    Logout,
    Shutdown,
}

struct Worker {
    client: reqwest::Client,
    emit: Emit,
    session: Option<Session>,
    attempt: u32,
    content_intent: bool,
    presence_enabled: bool,
    rules: Vec<GameRule>,
    running: BTreeSet<String>,
    active: Option<(String, i64)>,
}

impl Worker {
    fn new(client: reqwest::Client, emit: Emit) -> Self {
        Self {
            client,
            emit,
            session: None,
            attempt: 0,
            content_intent: true,
            presence_enabled: true,
            rules: Vec::new(),
            running: BTreeSet::new(),
            active: None,
        }
    }

    async fn run(mut self, mut cmd_rx: UnboundedReceiver<Command>) {
        loop {
            if self.session.is_none() {
                match cmd_rx.recv().await {
                    Some(cmd) => self.handle_offline(cmd).await,
                    None => return,
                }
                continue;
            }
            let Some(session) = self.session.clone() else {
                continue;
            };

            if self.attempt == 0 {
                self.emit.send(Event::Connection(ConnectionStatus::Connecting));
            }

            let flow = self.run_connection(&session, &mut cmd_rx).await;
            match flow {
                Flow::Shutdown => return,
                Flow::AuthFailed(message) => {
                    self.session = None;
                    self.attempt = 0;
                    self.emit.send(Event::AuthFailed(message));
                }
                Flow::Logout => {
                    self.session = None;
                    self.attempt = 0;
                    self.content_intent = true;
                    self.emit.send(Event::LoggedOut);
                }
                Flow::Relogin(new_session) => {
                    self.session = Some(new_session);
                    self.attempt = 0;
                    self.content_intent = true;
                    self.active = None;
                    self.update_active();
                }
                Flow::IntentsFallback => {
                    // `content_intent` was already cleared for this session.
                    self.attempt = 0;
                    self.emit.send(Event::Notice(
                        "This bot has no Message Content intent. Reading text in server channels can be limited. Enable \"Message Content Intent\" in the Discord Developer Portal for full access.".to_string(),
                    ));
                }
                Flow::Reconnect { reason } => {
                    self.attempt = self.attempt.saturating_add(1);
                    let seconds = (1u64 << self.attempt.min(4)).min(30);
                    self.emit.send(Event::Connection(ConnectionStatus::Reconnecting {
                        attempt: self.attempt,
                        reason,
                    }));
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
                    loop {
                        tokio::select! {
                            _ = tokio::time::sleep_until(deadline) => break,
                            cmd = cmd_rx.recv() => {
                                match cmd {
                                    None => return,
                                    Some(Command::Logout) => {
                                        self.session = None;
                                        self.attempt = 0;
                                        self.content_intent = true;
                                        self.emit.send(Event::LoggedOut);
                                        break;
                                    }
                                    Some(Command::Login { token, kind }) => {
                                        if let Some(new_session) = self.make_session(token, kind) {
                                            self.session = Some(new_session);
                                            self.attempt = 0;
                                            self.content_intent = true;
                                            self.active = None;
                                            self.update_active();
                                            break;
                                        }
                                    }
                                    Some(Command::LoadGuild { .. }) | Some(Command::LoadChannel { .. }) => {
                                        self.emit.send(Event::Error(
                                            "Still reconnecting to Discord. Try again in a moment.".to_string(),
                                        ));
                                    }
                                    Some(Command::SendMessage { .. }) => {
                                        self.emit.send(Event::SendFailed {
                                            message: "Still reconnecting to Discord. Your message was not sent.".to_string(),
                                        });
                                    }
                                    Some(other) => self.handle_offline(other).await,
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn make_session(&mut self, token: String, kind: TokenKind) -> Option<Session> {
        let trimmed = token.trim();
        let cleaned = if kind == TokenKind::Bot {
            let without_prefix = trimmed
                .strip_prefix("Bot ")
                .or_else(|| trimmed.strip_prefix("bot "))
                .unwrap_or(trimmed);
            without_prefix.trim()
        } else {
            trimmed
        };
        if cleaned.is_empty() {
            self.emit.send(Event::AuthFailed("Please enter a token.".to_string()));
            return None;
        }
        Some(Session { token: cleaned.to_string(), kind })
    }

    async fn handle_offline(&mut self, cmd: Command) {
        match cmd {
            Command::Login { token, kind } => {
                if let Some(session) = self.make_session(token, kind) {
                    self.session = Some(session);
                    self.attempt = 0;
                    self.content_intent = true;
                    self.active = None;
                    self.update_active();
                }
            }
            Command::Logout => {
                self.session = None;
                self.attempt = 0;
                self.emit.send(Event::LoggedOut);
            }
            Command::LoadGuild { .. } | Command::LoadChannel { .. } => {
                self.emit.send(Event::Error("Not logged in.".to_string()));
            }
            Command::SendMessage { .. } => {
                self.emit.send(Event::SendFailed { message: "Not logged in.".to_string() });
            }
            Command::SetPresenceConfig { enabled, rules } => {
                self.presence_enabled = enabled;
                self.rules = rules;
                self.update_active();
            }
            Command::RunningApps(apps) => {
                self.running = apps.into_iter().map(|app| app.to_ascii_lowercase()).collect();
                self.update_active();
            }
        }
    }

    fn compute_active_game(&self) -> Option<String> {
        if !self.presence_enabled {
            return None;
        }
        let running: Vec<String> = self.running.iter().cloned().collect();
        active_game(&self.rules, &running).map(|name| name.chars().take(128).collect())
    }

    /// Recompute "Playing X". Returns true when the shown game changed.
    fn update_active(&mut self) -> bool {
        let next = self.compute_active_game();
        let same = match (&self.active, &next) {
            (Some((current, _)), Some(next_name)) => current == next_name,
            (None, None) => true,
            _ => false,
        };
        if same {
            return false;
        }
        self.active = next.map(|name| (name, now_ms()));
        self.emit
            .send(Event::ActivePresence(self.active.as_ref().map(|(name, _)| name.clone())));
        true
    }

    fn presence_json(&self) -> Value {
        let activities = match &self.active {
            Some((name, started)) if self.presence_enabled => {
                json!([{
                    "name": name,
                    "type": 0,
                    "timestamps": { "start": started }
                }])
            }
            _ => json!([]),
        };
        json!({
            "since": Value::Null,
            "activities": activities,
            "status": "online",
            "afk": false
        })
    }

    fn identify_payload(&self, session: &Session) -> Value {
        let intents: u64 = if session.kind == TokenKind::Bot && !self.content_intent {
            // GUILDS | GUILD_MESSAGES | DIRECT_MESSAGES (no privileged intent)
            (1 << 0) | (1 << 9) | (1 << 12)
        } else {
            // GUILDS | GUILD_MESSAGES | DIRECT_MESSAGES | MESSAGE_CONTENT
            (1 << 0) | (1 << 9) | (1 << 12) | (1 << 15)
        };
        let os = if cfg!(target_os = "windows") { "Windows" } else { "Linux" };
        json!({
            "op": 2,
            "d": {
                "token": session.token,
                "properties": { "os": os, "browser": "Azure", "device": "Azure" },
                "compress": false,
                "large_threshold": 100,
                "intents": intents,
                "presence": self.presence_json()
            }
        })
    }

    async fn send_presence(&self, ws: &mut Ws) -> Result<(), String> {
        let payload = json!({ "op": 3, "d": self.presence_json() });
        ws.send(WsMessage::text(payload.to_string()))
            .await
            .map_err(|_| "Connection lost while updating presence.".to_string())
    }

    fn flow_for_close(&mut self, code: u16, session: &Session) -> Flow {
        match code {
            4004 => Flow::AuthFailed("Discord rejected this token. Check the token and the login type.".to_string()),
            4014 => {
                if session.kind == TokenKind::Bot && self.content_intent {
                    self.content_intent = false;
                    Flow::IntentsFallback
                } else {
                    Flow::AuthFailed(
                        "Discord refused the gateway connection (close code 4014: disallowed intents). Check the bot's Gateway Intents in the Discord Developer Portal."
                            .to_string(),
                    )
                }
            }
            4013 => Flow::AuthFailed(
                "Discord refused the gateway intents (close code 4013). Check the bot's Gateway Intents in the Developer Portal."
                    .to_string(),
            ),
            4010 | 4011 | 4012 => Flow::AuthFailed(format!(
                "Discord refused the gateway connection (close code {code}). Check the bot settings in the Developer Portal."
            )),
            4008 => Flow::Reconnect { reason: "Discord is rate limiting connections. Waiting a moment.".to_string() },
            _ => Flow::Reconnect {
                reason: if code == 0 {
                    "Discord closed the connection.".to_string()
                } else {
                    format!("Discord closed the connection (code {code}).")
                },
            },
        }
    }

    async fn run_connection(&mut self, session: &Session, cmd_rx: &mut UnboundedReceiver<Command>) -> Flow {
        let (mut ws, _) = match connect_async(GATEWAY_URL).await {
            Ok(pair) => pair,
            Err(_) => {
                return Flow::Reconnect {
                    reason: "Cannot reach Discord. Check your internet connection.".to_string(),
                }
            }
        };

        let mut heartbeat_interval: Option<Duration> = None;
        let mut next_heartbeat: Option<tokio::time::Instant> = None;
        let mut awaiting_ack = false;
        let mut last_seq: Option<u64> = None;
        let mut ready = false;

        loop {
            tokio::select! {
                cmd = cmd_rx.recv() => {
                    let Some(cmd) = cmd else {
                        let _ = ws.close(None).await;
                        return Flow::Shutdown;
                    };
                    match cmd {
                        Command::Login { token, kind } => {
                            if let Some(new_session) = self.make_session(token, kind) {
                                let _ = ws.close(None).await;
                                return Flow::Relogin(new_session);
                            }
                        }
                        Command::Logout => {
                            let _ = ws.close(None).await;
                            return Flow::Logout;
                        }
                        Command::SetPresenceConfig { enabled, rules } => {
                            self.presence_enabled = enabled;
                            self.rules = rules;
                            self.update_active();
                            if ready {
                                if let Err(reason) = self.send_presence(&mut ws).await {
                                    return Flow::Reconnect { reason };
                                }
                            }
                        }
                        Command::RunningApps(apps) => {
                            self.running = apps.into_iter().map(|app| app.to_ascii_lowercase()).collect();
                            let changed = self.update_active();
                            if ready && changed {
                                if let Err(reason) = self.send_presence(&mut ws).await {
                                    return Flow::Reconnect { reason };
                                }
                            }
                        }
                        Command::LoadGuild { guild_id } => {
                            match fetch_channels(&self.client, session, &guild_id).await {
                                Ok(channels) => self.emit.send(Event::ChannelsLoaded { guild_id, channels }),
                                Err(err) => self.emit.send(Event::Error(format!("Could not load channels: {err}"))),
                            }
                        }
                        Command::LoadChannel { channel_id } => {
                            match fetch_messages(&self.client, session, &channel_id).await {
                                Ok(messages) => self.emit.send(Event::MessagesLoaded { channel_id, messages }),
                                Err(err) => self.emit.send(Event::Error(format!("Could not load messages: {err}"))),
                            }
                        }
                        Command::SendMessage { channel_id, content } => {
                            match send_message(&self.client, session, &channel_id, &content).await {
                                Ok(message) => self.emit.send(Event::MessageSent(message)),
                                Err(err) => self.emit.send(Event::SendFailed {
                                    message: format!("Could not send message: {err}"),
                                }),
                            }
                        }
                    }
                }
                incoming = ws.next() => {
                    match incoming {
                        Some(Ok(WsMessage::Text(text))) => {
                            let payload: Value = match serde_json::from_str(text.as_str()) {
                                Ok(value) => value,
                                Err(_) => continue,
                            };
                            if let Some(seq) = payload.get("s").and_then(Value::as_u64) {
                                last_seq = Some(seq);
                            }
                            let op = payload.get("op").and_then(Value::as_u64).unwrap_or(0);
                            match op {
                                10 => {
                                    let interval_ms = payload
                                        .get("d")
                                        .and_then(|d| d.get("heartbeat_interval"))
                                        .and_then(Value::as_u64)
                                        .unwrap_or(41_250)
                                        .max(1_000);
                                    heartbeat_interval = Some(Duration::from_millis(interval_ms));
                                    next_heartbeat = Some(tokio::time::Instant::now() + Duration::from_millis(interval_ms));
                                    awaiting_ack = false;
                                    let identify = self.identify_payload(session);
                                    if ws.send(WsMessage::text(identify.to_string())).await.is_err() {
                                        return Flow::Reconnect {
                                            reason: "Connection lost while logging in.".to_string(),
                                        };
                                    }
                                }
                                11 => awaiting_ack = false,
                                1 => {
                                    let heartbeat = json!({ "op": 1, "d": last_seq });
                                    if ws.send(WsMessage::text(heartbeat.to_string())).await.is_err() {
                                        return Flow::Reconnect {
                                            reason: "Connection lost while sending a heartbeat.".to_string(),
                                        };
                                    }
                                }
                                7 => {
                                    return Flow::Reconnect {
                                        reason: "Discord asked the client to reconnect.".to_string(),
                                    };
                                }
                                9 => {
                                    return Flow::Reconnect {
                                        reason: "The Discord session ended. Reconnecting.".to_string(),
                                    };
                                }
                                0 => {
                                    let event_name = payload.get("t").and_then(Value::as_str).unwrap_or("");
                                    let data = payload.get("d").cloned().unwrap_or(Value::Null);
                                    match event_name {
                                        "READY" => {
                                            match serde_json::from_value::<ReadyPayload>(data) {
                                                Ok(ready_data) => {
                                                    ready = true;
                                                    self.attempt = 0;
                                                    self.emit.send(Event::Connection(ConnectionStatus::Connected));
                                                    self.emit.send(Event::Ready { user: ready_data.user, kind: session.kind });
                                                    if let Err(reason) = self.send_presence(&mut ws).await {
                                                        return Flow::Reconnect { reason };
                                                    }
                                                    match fetch_guilds(&self.client, session).await {
                                                        Ok(guilds) => self.emit.send(Event::GuildsLoaded(guilds)),
                                                        Err(err) => {
                                                            self.emit.send(Event::Error(format!("Could not load servers: {err}")));
                                                            self.emit.send(Event::GuildsLoaded(Vec::new()));
                                                        }
                                                    }
                                                }
                                                Err(_) => {
                                                    return Flow::Reconnect {
                                                        reason: "Discord sent an unexpected login reply.".to_string(),
                                                    };
                                                }
                                            }
                                        }
                                        "MESSAGE_CREATE" => {
                                            if let Ok(message) = serde_json::from_value::<Message>(data) {
                                                if !message.id.is_empty() && !message.channel_id.is_empty() {
                                                    self.emit.send(Event::MessageCreate(message));
                                                }
                                            }
                                        }
                                        "MESSAGE_UPDATE" => {
                                            if let Ok(message) = serde_json::from_value::<Message>(data) {
                                                // Embed-only updates have no author. Ignore those so cached text is not lost.
                                                if !message.id.is_empty() && !message.channel_id.is_empty() && !message.author.id.is_empty() {
                                                    self.emit.send(Event::MessageUpdate(message));
                                                }
                                            }
                                        }
                                        "MESSAGE_DELETE" => {
                                            if let (Some(id), Some(channel_id)) = (
                                                data.get("id").and_then(Value::as_str),
                                                data.get("channel_id").and_then(Value::as_str),
                                            ) {
                                                self.emit.send(Event::MessageDelete {
                                                    id: id.to_string(),
                                                    channel_id: channel_id.to_string(),
                                                });
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                _ => {}
                            }
                        }
                        Some(Ok(WsMessage::Ping(payload))) => {
                            if ws.send(WsMessage::Pong(payload)).await.is_err() {
                                return Flow::Reconnect { reason: "Connection lost.".to_string() };
                            }
                        }
                        Some(Ok(WsMessage::Close(frame))) => {
                            let code = frame.map(|f| u16::from(f.code)).unwrap_or(0);
                            return self.flow_for_close(code, session);
                        }
                        Some(Ok(_)) => {}
                        Some(Err(_)) => {
                            return Flow::Reconnect {
                                reason: "The Discord connection was lost. Reconnecting.".to_string(),
                            };
                        }
                        None => {
                            return Flow::Reconnect {
                                reason: "Discord closed the connection. Reconnecting.".to_string(),
                            };
                        }
                    }
                }
                _ = wait_until(next_heartbeat), if next_heartbeat.is_some() => {
                    if awaiting_ack {
                        return Flow::Reconnect {
                            reason: "Discord did not answer the last heartbeat.".to_string(),
                        };
                    }
                    let Some(interval) = heartbeat_interval else { continue; };
                    let heartbeat = json!({ "op": 1, "d": last_seq });
                    if ws.send(WsMessage::text(heartbeat.to_string())).await.is_err() {
                        return Flow::Reconnect {
                            reason: "Connection lost while sending a heartbeat.".to_string(),
                        };
                    }
                    awaiting_ack = true;
                    next_heartbeat = Some(tokio::time::Instant::now() + interval);
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct ReadyPayload {
    #[serde(default)]
    user: DiscordUser,
}

async fn wait_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending::<()>().await,
    }
}

// ---------------------------------------------------------------------------
// REST helpers
// ---------------------------------------------------------------------------

enum ApiMethod {
    Get,
    Post,
}

fn auth_header(session: &Session) -> String {
    match session.kind {
        TokenKind::Bot => format!("Bot {}", session.token),
        TokenKind::User => session.token.clone(),
    }
}

fn net_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        "Discord did not answer in time. Try again.".to_string()
    } else if err.is_connect() {
        "Cannot reach Discord. Check your internet connection.".to_string()
    } else {
        format!("Network error: {err}")
    }
}

async fn api_request(
    client: &reqwest::Client,
    session: &Session,
    method: ApiMethod,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let url = format!("{API_BASE}{path}");
    let auth = auth_header(session);

    for attempt in 0..3 {
        let mut request = match method {
            ApiMethod::Get => client.get(&url),
            ApiMethod::Post => client.post(&url),
        };
        request = request
            .header(reqwest::header::AUTHORIZATION, &auth)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(body) = &body {
            request = request.json(body);
        }

        let response = match request.send().await {
            Ok(response) => response,
            Err(err) => return Err(net_error(&err)),
        };
        let status = response.status();
        let text = response.text().await.unwrap_or_default();

        if status.is_success() {
            if text.trim().is_empty() {
                return Ok(Value::Null);
            }
            return serde_json::from_str(&text)
                .map_err(|err| format!("Discord sent an unexpected response ({err})."));
        }

        let error_json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status.as_u16() == 429 {
            if attempt < 2 {
                let wait = error_json
                    .get("retry_after")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0)
                    .clamp(0.3, 30.0);
                tokio::time::sleep(Duration::from_secs_f64(wait + 0.1)).await;
                continue;
            }
            return Err("Discord is rate limiting this action. Wait a second and try again.".to_string());
        }

        let detail = error_json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        return Err(match status.as_u16() {
            401 => "Discord rejected the token. Check the token and the login type.".to_string(),
            403 => {
                if detail.is_empty() {
                    "Discord denied access. Check that the bot is in this server and has permission to read and send messages in this channel.".to_string()
                } else {
                    format!("Discord denied access ({detail}). Check the bot's channel permissions.")
                }
            }
            404 => "Discord could not find that server, channel or message. It may be deleted, or the bot cannot see it.".to_string(),
            code => {
                if detail.is_empty() {
                    format!("Discord returned an error (HTTP {code}).")
                } else {
                    format!("Discord returned an error (HTTP {code}: {detail}).")
                }
            }
        });
    }
    Err("The request did not complete.".to_string())
}

async fn fetch_guilds(client: &reqwest::Client, session: &Session) -> Result<Vec<Guild>, String> {
    let value = api_request(client, session, ApiMethod::Get, "/users/@me/guilds?with_counts=true", None).await?;
    let array = value
        .as_array()
        .ok_or_else(|| "Discord sent an unexpected server list.".to_string())?;
    Ok(array
        .iter()
        .filter_map(|item| serde_json::from_value::<Guild>(item.clone()).ok())
        .filter(|guild| !guild.id.is_empty())
        .collect())
}

async fn fetch_channels(client: &reqwest::Client, session: &Session, guild_id: &str) -> Result<Vec<Channel>, String> {
    let path = format!("/guilds/{guild_id}/channels");
    let value = api_request(client, session, ApiMethod::Get, &path, None).await?;
    let array = value
        .as_array()
        .ok_or_else(|| "Discord sent an unexpected channel list.".to_string())?;
    let mut channels: Vec<Channel> = array
        .iter()
        .filter_map(|item| serde_json::from_value::<Channel>(item.clone()).ok())
        .filter(|channel| channel.is_text() && !channel.id.is_empty())
        .collect();
    channels.sort_by(|a, b| {
        a.position
            .unwrap_or(9999)
            .cmp(&b.position.unwrap_or(9999))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    Ok(channels)
}

async fn fetch_messages(client: &reqwest::Client, session: &Session, channel_id: &str) -> Result<Vec<Message>, String> {
    let path = format!("/channels/{channel_id}/messages?limit=50");
    let value = api_request(client, session, ApiMethod::Get, &path, None).await?;
    let array = value
        .as_array()
        .ok_or_else(|| "Discord sent an unexpected message list.".to_string())?;
    let mut messages: Vec<Message> = array
        .iter()
        .filter_map(|item| serde_json::from_value::<Message>(item.clone()).ok())
        .filter(|message| !message.id.is_empty())
        .collect();
    // Discord returns newest first; show oldest first.
    messages.reverse();
    Ok(messages)
}

async fn send_message(
    client: &reqwest::Client,
    session: &Session,
    channel_id: &str,
    content: &str,
) -> Result<Message, String> {
    let path = format!("/channels/{channel_id}/messages");
    let body = json!({ "content": content, "tts": false });
    let value = api_request(client, session, ApiMethod::Post, &path, Some(body)).await?;
    serde_json::from_value::<Message>(value)
        .map_err(|err| format!("Discord sent an unexpected reply to the new message ({err})."))
}
