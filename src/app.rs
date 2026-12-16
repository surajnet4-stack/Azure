//! Azure UI. Immediate-mode egui: no web view, no browser engine, low RAM.
//! Only the open channel's messages (up to 200) are kept in memory.

use crate::config::{
    display_name_from_exe, normalize_exe, Config, GameRule, TokenKind, APP_VERSION, MAX_MESSAGES,
    MAX_MESSAGE_LEN,
};
use crate::discord::{
    self, Channel, Command, ConnectionStatus, DiscordUser, Event, Guild, Message,
};
use crate::format::{content_job, day_label, format_time, resolve_content, short_text};
use crate::game;
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Layout, Margin, Rect, RichText, Sense, Stroke,
    Ui, Vec2,
};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

const BG_RAIL: Color32 = Color32::from_rgb(0x1e, 0x1f, 0x22);
const BG_SIDEBAR: Color32 = Color32::from_rgb(0x2b, 0x2d, 0x31);
const BG_CHAT: Color32 = Color32::from_rgb(0x31, 0x33, 0x38);
const BG_INPUT: Color32 = Color32::from_rgb(0x38, 0x3a, 0x40);
const BG_SELECTED: Color32 = Color32::from_rgb(0x40, 0x42, 0x49);
const BG_FOOTER: Color32 = Color32::from_rgb(0x23, 0x24, 0x28);
const TEXT_NORMAL: Color32 = Color32::from_rgb(0xdb, 0xde, 0xe1);
const TEXT_STRONG: Color32 = Color32::from_rgb(0xf2, 0xf3, 0xf5);
const TEXT_MUTED: Color32 = Color32::from_rgb(0x94, 0x9b, 0xa4);
const BLURPLE: Color32 = Color32::from_rgb(0x58, 0x65, 0xf2);
const GREEN: Color32 = Color32::from_rgb(0x57, 0xf2, 0x87);
const YELLOW: Color32 = Color32::from_rgb(0xfe, 0xe7, 0x5c);
const RED: Color32 = Color32::from_rgb(0xf2, 0x3f, 0x43);
const LINK: Color32 = Color32::from_rgb(0x00, 0xa8, 0xfc);
const BLURPLE_LIGHT: Color32 = Color32::from_rgb(0x8e, 0x9b, 0xff);

const AVATAR_COLORS: [Color32; 10] = [
    Color32::from_rgb(0x58, 0x65, 0xf2),
    Color32::from_rgb(0x3b, 0xa5, 0x5c),
    Color32::from_rgb(0xed, 0x42, 0x45),
    Color32::from_rgb(0xe8, 0x8a, 0x1c),
    Color32::from_rgb(0xeb, 0x45, 0x9e),
    Color32::from_rgb(0x9b, 0x59, 0xb6),
    Color32::from_rgb(0x1a, 0xbc, 0x9c),
    Color32::from_rgb(0x2f, 0x7d, 0xd6),
    Color32::from_rgb(0xc0, 0x5a, 0x2e),
    Color32::from_rgb(0x5d, 0x6a, 0x8a),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Login,
    Main,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MainView {
    Chat,
    Settings,
}

enum SidebarAction {
    None,
    SelectChannel(String),
    OpenSettings,
}

pub struct AzureApp {
    config: Config,
    cmd_tx: UnboundedSender<Command>,
    evt_rx: Receiver<Event>,

    screen: Screen,
    view: MainView,

    // Login form
    token_input: String,
    token_kind: TokenKind,
    show_token: bool,
    remember_token: bool,
    logging_in: bool,
    login_error: Option<String>,
    conn: ConnectionStatus,

    // Account and open data
    user: Option<DiscordUser>,
    active_kind: TokenKind,
    guilds: Vec<Guild>,
    channels: Vec<Channel>,
    selected_guild: Option<String>,
    selected_channel: Option<String>,
    messages: Vec<Message>,
    messages_channel: Option<String>,
    messages_loading: bool,
    draft: String,
    in_flight_send: Option<String>,
    focus_draft: bool,

    // Local unread markers (per channel + for servers not opened yet)
    unread_channels: HashMap<String, u32>,
    guild_extra: HashMap<String, u32>,

    // Presence and settings
    active_game: Option<String>,
    running_apps: Vec<String>,
    app_filter: String,
    custom_exe: String,
    last_beep: Option<Instant>,
    window_focused: bool,

    // Banners above the chat
    notice: Option<String>,
    error: Option<String>,
}

impl AzureApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_style(&cc.egui_ctx);
        let config = Config::load();
        let (cmd_tx, evt_rx) = discord::spawn_worker(cc.egui_ctx.clone());
        game::spawn_detector(cmd_tx.clone(), cc.egui_ctx.clone());

        let mut app = Self {
            token_input: config.token.clone(),
            token_kind: config.token_kind,
            remember_token: config.remember_token,
            config,
            cmd_tx,
            evt_rx,
            screen: Screen::Login,
            view: MainView::Chat,
            show_token: false,
            logging_in: false,
            login_error: None,
            conn: ConnectionStatus::Offline,
            user: None,
            active_kind: TokenKind::Bot,
            guilds: Vec::new(),
            channels: Vec::new(),
            selected_guild: None,
            selected_channel: None,
            messages: Vec::new(),
            messages_channel: None,
            messages_loading: false,
            draft: String::new(),
            in_flight_send: None,
            focus_draft: false,
            unread_channels: HashMap::new(),
            guild_extra: HashMap::new(),
            active_game: None,
            running_apps: Vec::new(),
            app_filter: String::new(),
            custom_exe: String::new(),
            last_beep: None,
            window_focused: true,
            notice: None,
            error: None,
        };

        app.push_presence_config();

        // Auto-login when a remembered token is saved.
        if app.config.remember_token && !app.config.token.trim().is_empty() {
            let token = app.config.token.clone();
            let kind = app.config.token_kind;
            app.start_login(token, kind, true);
        }

        app
    }

    fn push_presence_config(&self) {
        let _ = self.cmd_tx.send(Command::SetPresenceConfig {
            enabled: self.config.presence_enabled,
            rules: self.config.game_rules.clone(),
        });
    }

    fn persist(&mut self) {
        if let Err(err) = self.config.save() {
            self.error = Some(format!("Could not save settings: {err}"));
        }
    }

    fn reset_session_data(&mut self) {
        self.user = None;
        self.guilds.clear();
        self.channels.clear();
        self.selected_guild = None;
        self.selected_channel = None;
        self.messages.clear();
        self.messages_channel = None;
        self.messages_loading = false;
        self.draft.clear();
        self.in_flight_send = None;
        self.focus_draft = false;
        self.unread_channels.clear();
        self.guild_extra.clear();
        self.notice = None;
        self.error = None;
        self.view = MainView::Chat;
        self.conn = ConnectionStatus::Offline;
    }

    fn start_login(&mut self, token: String, kind: TokenKind, remember: bool) {
        let raw = token.trim();
        let raw = if kind == TokenKind::Bot {
            raw.strip_prefix("Bot ")
                .or_else(|| raw.strip_prefix("bot "))
                .unwrap_or(raw)
                .trim()
        } else {
            raw
        };
        if raw.is_empty() {
            self.login_error = Some("Please enter a token.".to_string());
            self.logging_in = false;
            return;
        }
        let raw = raw.to_string();
        self.token_input = raw.clone();
        self.token_kind = kind;
        self.remember_token = remember;
        self.config.token_kind = kind;
        self.config.remember_token = remember;
        self.config.token = if remember { raw.clone() } else { String::new() };
        if let Err(err) = self.config.save() {
            self.login_error = Some(format!("Could not save config: {err}"));
        }

        self.reset_session_data();
        self.screen = Screen::Login;
        self.logging_in = true;
        self.conn = ConnectionStatus::Connecting;
        let _ = self.cmd_tx.send(Command::Login { token: raw, kind });
    }

    fn cancel_login(&mut self) {
        self.logging_in = false;
        self.login_error = None;
        self.conn = ConnectionStatus::Offline;
        self.config.token.clear();
        self.persist();
        let _ = self.cmd_tx.send(Command::Logout);
    }

    fn perform_logout(&mut self) {
        self.config.token.clear();
        self.persist();
        let _ = self.cmd_tx.send(Command::Logout);
        self.reset_session_data();
        self.screen = Screen::Login;
        self.logging_in = false;
        self.login_error = None;
        self.login_status_clear();
        self.token_input.clear();
        self.token_kind = self.config.token_kind;
        self.remember_token = self.config.remember_token;
    }

    fn login_status_clear(&mut self) {
        self.conn = ConnectionStatus::Offline;
    }

    fn login_status(&self) -> String {
        match &self.conn {
            ConnectionStatus::Reconnecting { attempt, .. } => {
                format!("Connection problem. Retrying (attempt {attempt})...")
            }
            _ => "Connecting to Discord...".to_string(),
        }
    }

    fn footer_status_line(&self) -> String {
        let online = self.conn == ConnectionStatus::Connected;
        if online {
            match &self.active_game {
                Some(game) => format!("Playing {game}"),
                None => "Online".to_string(),
            }
        } else {
            match &self.conn {
                ConnectionStatus::Connecting => "Connecting...".to_string(),
                ConnectionStatus::Reconnecting { .. } => "Reconnecting...".to_string(),
                _ => "Offline".to_string(),
            }
        }
    }

    fn status_color(&self) -> Color32 {
        let online = self.conn == ConnectionStatus::Connected;
        if online && self.active_game.is_some() {
            GREEN
        } else {
            match self.conn {
                ConnectionStatus::Connected => TEXT_MUTED,
                ConnectionStatus::Connecting | ConnectionStatus::Reconnecting { .. } => YELLOW,
                ConnectionStatus::Offline => Color32::from_rgb(0xff, 0x7a, 0x7e),
            }
        }
    }

    fn guild_unread(&self, guild_id: &str) -> u32 {
        let mut total = *self.guild_extra.get(guild_id).unwrap_or(&0);
        if self.selected_guild.as_deref() == Some(guild_id) {
            for channel in &self.channels {
                total += *self.unread_channels.get(&channel.id).unwrap_or(&0);
            }
        }
        total
    }

    fn select_guild(&mut self, guild_id: String) {
        if self.selected_guild.as_deref() == Some(guild_id.as_str()) && !self.channels.is_empty() {
            return;
        }
        self.selected_guild = Some(guild_id.clone());
        self.channels.clear();
        self.selected_channel = None;
        self.messages.clear();
        self.messages_channel = None;
        self.messages_loading = false;
        self.draft.clear();
        self.in_flight_send = None;
        self.error = None;
        self.view = MainView::Chat;
        self.guild_extra.remove(&guild_id);
        let _ = self.cmd_tx.send(Command::LoadGuild { guild_id });
    }

    fn select_channel(&mut self, channel_id: String) {
        if self.selected_channel.as_deref() == Some(channel_id.as_str()) {
            self.view = MainView::Chat;
            return;
        }
        self.selected_channel = Some(channel_id.clone());
        self.messages.clear();
        self.messages_channel = None;
        self.messages_loading = true;
        self.draft.clear();
        self.in_flight_send = None;
        self.focus_draft = true;
        self.error = None;
        self.unread_channels.remove(&channel_id);
        self.view = MainView::Chat;
        let _ = self.cmd_tx.send(Command::LoadChannel { channel_id });
    }

    fn send_draft(&mut self, channel_id: &str) {
        if self.in_flight_send.is_some() {
            return;
        }
        let text: String = self
            .draft
            .trim()
            .chars()
            .take(MAX_MESSAGE_LEN)
            .collect();
        if text.is_empty() {
            return;
        }
        self.in_flight_send = Some(text.clone());
        self.draft.clear();
        self.focus_draft = true;
        let _ = self.cmd_tx.send(Command::SendMessage {
            channel_id: channel_id.to_string(),
            content: text,
        });
    }

    fn notify_unread(&mut self) {
        if !self.config.notification_sound {
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.last_beep {
            if now.duration_since(last) < Duration::from_millis(1200) {
                return;
            }
        }
        self.last_beep = Some(now);
        game::play_notification_sound();
    }

    fn add_game(&mut self, raw_exe: &str) -> bool {
        let exe = normalize_exe(raw_exe);
        if exe.is_empty() || self.config.game_rules.iter().any(|rule| rule.exe == exe) {
            return false;
        }
        let name = display_name_from_exe(&exe);
        self.config.game_rules.push(GameRule {
            exe,
            name,
            enabled: true,
        });
        true
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            Event::Connection(status) => {
                self.conn = status;
            }
            Event::AuthFailed(message) => {
                self.logging_in = false;
                self.reset_session_data();
                self.screen = Screen::Login;
                self.login_error = Some(message);
                // A rejected token must not auto-login again on the next start.
                self.config.token.clear();
                self.persist();
            }
            Event::Ready { user, kind } => {
                // A Ready that arrives after Cancel must not open the main view.
                if self.screen == Screen::Login && !self.logging_in {
                    return;
                }
                self.logging_in = false;
                self.login_error = None;
                self.screen = Screen::Main;
                self.view = MainView::Chat;
                self.user = Some(user);
                self.active_kind = kind;
                self.conn = ConnectionStatus::Connected;
                self.error = None;
                self.token_input.clear();
            }
            Event::GuildsLoaded(guilds) => {
                if self.screen != Screen::Main {
                    return;
                }
                let current_valid = self
                    .selected_guild
                    .as_ref()
                    .map(|id| guilds.iter().any(|guild| &guild.id == id))
                    .unwrap_or(false);
                self.guilds = guilds;
                if !current_valid {
                    if let Some(first_id) = self.guilds.first().map(|guild| guild.id.clone()) {
                        self.selected_guild = None;
                        self.select_guild(first_id);
                    } else {
                        self.selected_guild = None;
                        self.channels.clear();
                        self.selected_channel = None;
                        self.messages.clear();
                        self.messages_channel = None;
                        self.messages_loading = false;
                    }
                }
            }
            Event::ChannelsLoaded { guild_id, channels } => {
                if self.selected_guild.as_deref() != Some(guild_id.as_str()) {
                    return;
                }
                let existing = self
                    .selected_channel
                    .as_ref()
                    .filter(|id| channels.iter().any(|channel| &channel.id == *id))
                    .cloned();
                self.channels = channels;
                self.guild_extra.remove(&guild_id);
                if self.channels.is_empty() {
                    self.selected_channel = None;
                    self.messages.clear();
                    self.messages_channel = None;
                    self.messages_loading = false;
                    return;
                }
                let target = existing.or_else(|| self.channels.first().map(|channel| channel.id.clone()));
                self.selected_channel = None;
                if let Some(target) = target {
                    self.select_channel(target);
                }
            }
            Event::MessagesLoaded { channel_id, mut messages } => {
                if self.selected_channel.as_deref() != Some(channel_id.as_str()) {
                    return;
                }
                if messages.len() > MAX_MESSAGES {
                    let extra = messages.len() - MAX_MESSAGES;
                    messages.drain(0..extra);
                }
                self.messages = messages;
                self.messages_channel = Some(channel_id);
                self.messages_loading = false;
                self.focus_draft = true;
            }
            Event::MessageCreate(message) => {
                if self.screen != Screen::Main {
                    return;
                }
                let channel_id = message.channel_id.clone();
                let mine = self
                    .user
                    .as_ref()
                    .map(|user| user.id == message.author.id)
                    .unwrap_or(false);
                if self.selected_channel.as_deref() == Some(channel_id.as_str()) {
                    // Open channel: add it if history is loaded. If history is
                    // still loading, the REST reply will include this message.
                    if self.messages_channel.as_deref() == Some(channel_id.as_str())
                        && !self.messages.iter().any(|existing| existing.id == message.id)
                    {
                        self.messages.push(message);
                        if self.messages.len() > MAX_MESSAGES {
                            let extra = self.messages.len() - MAX_MESSAGES;
                            self.messages.drain(0..extra);
                        }
                    }
                    // The open channel only counts as read while Azure has focus.
                    if !mine && !self.window_focused {
                        *self.unread_channels.entry(channel_id).or_insert(0) += 1;
                        self.notify_unread();
                    }
                    return;
                }
                if mine {
                    return;
                }
                let Some(guild_id) = message.guild_id.clone() else {
                    return;
                };
                if self.selected_guild.as_deref() == Some(guild_id.as_str()) {
                    if self.channels.iter().any(|channel| channel.id == channel_id) {
                        *self.unread_channels.entry(channel_id).or_insert(0) += 1;
                    }
                } else {
                    *self.guild_extra.entry(guild_id).or_insert(0) += 1;
                }
                self.notify_unread();
            }
            Event::MessageUpdate(message) => {
                if self.selected_channel.as_deref() != Some(message.channel_id.as_str()) {
                    return;
                }
                if self.messages_channel.as_deref() != Some(message.channel_id.as_str()) {
                    return;
                }
                if let Some(existing) = self.messages.iter_mut().find(|item| item.id == message.id) {
                    *existing = message;
                }
            }
            Event::MessageDelete { id, channel_id } => {
                if self.selected_channel.as_deref() == Some(channel_id.as_str()) {
                    self.messages.retain(|message| message.id != id);
                }
            }
            Event::MessageSent(message) => {
                self.in_flight_send = None;
                self.focus_draft = true;
                let channel_id = message.channel_id.clone();
                if self.selected_channel.as_deref() == Some(channel_id.as_str())
                    && self.messages_channel.as_deref() == Some(channel_id.as_str())
                    && !self.messages.iter().any(|existing| existing.id == message.id)
                {
                    self.messages.push(message);
                    if self.messages.len() > MAX_MESSAGES {
                        let extra = self.messages.len() - MAX_MESSAGES;
                        self.messages.drain(0..extra);
                    }
                }
            }
            Event::SendFailed { message } => {
                if let Some(text) = self.in_flight_send.take() {
                    if self.draft.trim().is_empty() {
                        self.draft = text;
                    }
                }
                self.error = Some(message);
            }
            Event::ActivePresence(name) => {
                self.active_game = name;
            }
            Event::Notice(text) => {
                self.notice = Some(text);
            }
            Event::Error(text) => {
                self.messages_loading = false;
                self.error = Some(text);
            }
            Event::LoggedOut => {
                if self.logging_in {
                    self.logging_in = false;
                    self.conn = ConnectionStatus::Offline;
                } else if self.screen == Screen::Main {
                    self.reset_session_data();
                    self.screen = Screen::Login;
                    self.token_input.clear();
                } else {
                    self.conn = ConnectionStatus::Offline;
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Login screen
    // -----------------------------------------------------------------------

    fn show_login(&mut self, ctx: &egui::Context) {
        let mut want_login = false;
        let mut want_cancel = false;

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG_RAIL))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("azure_login_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(56.0);
                            egui::Frame::none()
                                .fill(BG_SIDEBAR)
                                .rounding(14.0)
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x3a, 0x3c, 0x43)))
                                .inner_margin(Margin::same(26.0))
                                .show(ui, |ui| {
                                    ui.set_width(440.0);
                                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                        ui.horizontal(|ui| {
                                            let (rect, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
                                            ui.painter().rect_filled(rect, 13.0, BLURPLE);
                                            ui.painter().text(
                                                rect.center(),
                                                Align2::CENTER_CENTER,
                                                "A",
                                                FontId::proportional(27.0),
                                                Color32::WHITE,
                                            );
                                            ui.add_space(4.0);
                                            ui.vertical(|ui| {
                                                ui.label(RichText::new("Azure").strong().size(27.0).color(TEXT_STRONG));
                                                ui.label(RichText::new("A light Discord client for Windows").size(13.0).color(TEXT_MUTED));
                                            });
                                        });
                                        ui.add_space(18.0);
                                        ui.label(RichText::new("LOGIN TYPE").strong().size(11.0).color(TEXT_MUTED));
                                        ui.add_space(2.0);
                                        ui.horizontal(|ui| {
                                            ui.radio_value(
                                                &mut self.token_kind,
                                                TokenKind::Bot,
                                                RichText::new("Bot token (recommended, safe)").color(TEXT_NORMAL),
                                            );
                                            ui.radio_value(
                                                &mut self.token_kind,
                                                TokenKind::User,
                                                RichText::new("User token").color(TEXT_NORMAL),
                                            );
                                        });

                                        if self.token_kind == TokenKind::User {
                                            ui.add_space(8.0);
                                            egui::Frame::none()
                                                .fill(Color32::from_rgb(0x4a, 0x24, 0x24))
                                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x9c, 0x3a, 0x3a)))
                                                .rounding(8.0)
                                                .inner_margin(Margin::same(10.0))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.vertical(|ui| {
                                                        ui.label(
                                                            RichText::new("Warning")
                                                                .strong()
                                                                .color(Color32::from_rgb(0xff, 0xb3, 0xb8)),
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                "Discord's Terms of Service forbid user tokens in third-party clients. Using your user token can get your account banned. Use a bot token when you can.",
                                                            )
                                                            .color(Color32::from_rgb(0xff, 0xd4, 0xd4))
                                                            .size(12.5),
                                                        );
                                                    });
                                                });
                                        }

                                        ui.add_space(14.0);
                                        ui.label(RichText::new("TOKEN").strong().size(11.0).color(TEXT_MUTED));
                                        ui.add_space(2.0);
                                        let hint = match self.token_kind {
                                            TokenKind::Bot => "Paste your bot token",
                                            TokenKind::User => "Paste your user token",
                                        };
                                        let edit = egui::TextEdit::singleline(&mut self.token_input)
                                            .password(!self.show_token)
                                            .hint_text(hint)
                                            .desired_width(f32::INFINITY);
                                        let response = ui.add(edit);
                                        let enter = response.has_focus()
                                            && ui.input(|input| input.key_pressed(egui::Key::Enter));
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            ui.checkbox(&mut self.show_token, RichText::new("Show token").color(TEXT_NORMAL));
                                            ui.checkbox(
                                                &mut self.remember_token,
                                                RichText::new("Remember token on this PC").color(TEXT_NORMAL),
                                            );
                                        });

                                        if let Some(err) = self.login_error.clone() {
                                            ui.add_space(8.0);
                                            egui::Frame::none()
                                                .fill(Color32::from_rgb(0x4a, 0x24, 0x24))
                                                .rounding(7.0)
                                                .inner_margin(Margin::same(9.0))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.vertical(|ui| {
                                                        ui.label(
                                                            RichText::new(err)
                                                                .color(Color32::from_rgb(0xff, 0xd4, 0xd4))
                                                                .size(12.5),
                                                        );
                                                    });
                                                });
                                        }

                                        ui.add_space(10.0);
                                        if self.logging_in {
                                            ui.horizontal(|ui| {
                                                ui.spinner();
                                                ui.label(RichText::new(self.login_status()).color(TEXT_MUTED).size(13.0));
                                            });
                                            ui.add_space(8.0);
                                        }

                                        ui.horizontal(|ui| {
                                            let can_login = !self.logging_in && !self.token_input.trim().is_empty();
                                            let label = if self.logging_in { "Logging in..." } else { "Login" };
                                            let button = egui::Button::new(
                                                RichText::new(label).strong().color(Color32::WHITE).size(14.5),
                                            )
                                            .fill(if can_login { BLURPLE } else { Color32::from_rgb(0x47, 0x49, 0x50) })
                                            .stroke(Stroke::NONE)
                                            .rounding(6.0)
                                            .min_size(vec2(140.0, 38.0));
                                            if ui.add_enabled(can_login, button).clicked() || (enter && can_login) {
                                                want_login = true;
                                            }
                                            if self.logging_in {
                                                if ui
                                                    .add(
                                                        egui::Button::new(RichText::new("Cancel").color(TEXT_NORMAL))
                                                            .fill(BG_INPUT)
                                                            .stroke(Stroke::NONE)
                                                            .rounding(6.0)
                                                            .min_size(vec2(80.0, 38.0)),
                                                    )
                                                    .clicked()
                                                {
                                                    want_cancel = true;
                                                }
                                            }
                                        });

                                        ui.add_space(14.0);
                                        ui.separator();
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(
                                                "Bot login (safe): make a bot in the Discord Developer Portal, turn on Message Content Intent, invite it to your server, then paste its token here.",
                                            )
                                            .small()
                                            .color(TEXT_MUTED),
                                        );
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new("The token is saved only in %APPDATA%\\Azure\\config.json on this PC.")
                                                .small()
                                                .color(TEXT_MUTED),
                                        );
                                        ui.add_space(8.0);
                                        ui.label(RichText::new("Made by frz").small().color(TEXT_MUTED));
                                    });
                                });
                            ui.add_space(26.0);
                        });
                    });
            });

        let token = self.token_input.clone();
        let kind = self.token_kind;
        let remember = self.remember_token;
        if want_login {
            self.start_login(token, kind, remember);
        }
        if want_cancel {
            self.cancel_login();
        }
    }

    // -----------------------------------------------------------------------
    // Main view: server rail and channel sidebar
    // -----------------------------------------------------------------------

    fn show_server_rail(&mut self, ctx: &egui::Context) -> Option<String> {
        let mut picked: Option<String> = None;
        egui::SidePanel::left("azure_server_rail")
            .exact_width(72.0)
            .resizable(false)
            .frame(egui::Frame::none().fill(BG_RAIL))
            .show(ctx, |ui| {
                ui.add_space(8.0);
                // Small Azure mark at the top of the rail.
                let (rect, _) = ui.allocate_exact_size(vec2(72.0, 44.0), Sense::hover());
                let center = pos2(rect.center().x, rect.center().y);
                ui.painter().rect_filled(Rect::from_center_size(center, vec2(38.0, 38.0)), 12.0, BLURPLE);
                ui.painter().text(
                    center,
                    Align2::CENTER_CENTER,
                    "A",
                    FontId::proportional(22.0),
                    Color32::WHITE,
                );
                ui.add_space(2.0);
                rail_divider(ui);
                ui.add_space(4.0);

                egui::ScrollArea::vertical()
                    .id_salt("azure_server_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for guild in &self.guilds {
                            let selected = self.selected_guild.as_deref() == Some(guild.id.as_str());
                            let unread = self.guild_unread(&guild.id);
                            if server_button(ui, guild, selected, unread) {
                                picked = Some(guild.id.clone());
                            }
                        }
                        if self.guilds.is_empty() {
                            ui.add_space(10.0);
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new("No servers yet").small().color(TEXT_MUTED));
                            });
                        }
                    });
            });
        picked
    }

    fn show_channel_sidebar(&mut self, ctx: &egui::Context) -> SidebarAction {
        let mut action = SidebarAction::None;

        egui::SidePanel::left("azure_channel_sidebar")
            .exact_width(240.0)
            .resizable(false)
            .frame(egui::Frame::none().fill(BG_SIDEBAR))
            .show(ctx, |ui| {
                let guild_name = self
                    .selected_guild
                    .as_ref()
                    .and_then(|id| self.guilds.iter().find(|guild| &guild.id == id))
                    .map(|guild| guild.name.clone());

                // Header
                egui::TopBottomPanel::top("azure_guild_header")
                    .frame(
                        egui::Frame::none()
                            .fill(BG_SIDEBAR)
                            .inner_margin(Margin { left: 16.0, right: 12.0, top: 13.0, bottom: 10.0 }),
                    )
                    .show_inside(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match &guild_name {
                            Some(name) => {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(short_text(name, 26)).strong().size(15.0).color(TEXT_STRONG),
                                    ),
                                )
                                .on_hover_text(name);
                                ui.label(RichText::new("Text channels").small().color(TEXT_MUTED));
                            }
                            None => {
                                ui.label(RichText::new("Azure").strong().size(15.0).color(TEXT_STRONG));
                                ui.label(RichText::new("No server selected").small().color(TEXT_MUTED));
                            }
                        }
                    });

                // Footer with account, Settings and "Made by frz"
                let display_name = self
                    .user
                    .as_ref()
                    .map(|user| user.display_name().to_string())
                    .unwrap_or_else(|| "Not signed in".to_string());
                let user_id = self.user.as_ref().map(|user| user.id.clone()).unwrap_or_default();
                let status_line = self.footer_status_line();
                let status_color = self.status_color();
                egui::TopBottomPanel::bottom("azure_sidebar_footer")
                    .frame(
                        egui::Frame::none()
                            .fill(BG_FOOTER)
                            .inner_margin(Margin { left: 12.0, right: 12.0, top: 10.0, bottom: 10.0 }),
                    )
                    .show_inside(ui, |ui| {
                        ui.horizontal(|ui| {
                            avatar_circle(ui, &display_name, &user_id, 34.0);
                            ui.add_space(2.0);
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(short_text(&display_name, 24))
                                        .strong()
                                        .size(13.5)
                                        .color(TEXT_STRONG),
                                );
                                ui.label(
                                    RichText::new(short_text(&status_line, 28))
                                        .small()
                                        .color(status_color),
                                );
                            });
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let button = egui::Button::new(RichText::new("Settings").size(12.5).color(TEXT_NORMAL))
                                .fill(BG_INPUT)
                                .stroke(Stroke::NONE)
                                .rounding(5.0);
                            if ui.add(button).clicked() {
                                action = SidebarAction::OpenSettings;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("Made by frz").small().color(TEXT_MUTED));
                            });
                        });
                    });

                // Channel list
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(BG_SIDEBAR))
                    .show_inside(ui, |ui| {
                        if self.selected_guild.is_none() {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("Pick a server on the left.")
                                        .small()
                                        .color(TEXT_MUTED),
                                );
                            });
                        } else if self.channels.is_empty() {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("No text channels here, or they are still loading.")
                                        .small()
                                        .color(TEXT_MUTED),
                                );
                            });
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("azure_channel_scroll")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.add_space(6.0);
                                    for channel in &self.channels {
                                        let selected = self.selected_channel.as_deref() == Some(channel.id.as_str());
                                        let unread = *self.unread_channels.get(&channel.id).unwrap_or(&0);
                                        if channel_row(ui, channel, selected, unread) {
                                            action = SidebarAction::SelectChannel(channel.id.clone());
                                        }
                                    }
                                    ui.add_space(6.0);
                                });
                        }
                    });
            });

        action
    }

    // -----------------------------------------------------------------------
    // Chat panel
    // -----------------------------------------------------------------------

    fn show_chat_panel(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG_CHAT))
            .show(ctx, |ui| {
                self.chat_ui(ui);
            });
    }

    fn chat_ui(&mut self, ui: &mut Ui) {
        let channel = self.current_channel();

        // Channel header
        egui::TopBottomPanel::top("azure_chat_header")
            .exact_height(48.0)
            .frame(
                egui::Frame::none()
                    .fill(BG_CHAT)
                    .inner_margin(Margin { left: 18.0, right: 18.0, top: 0.0, bottom: 0.0 }),
            )
            .show_inside(ui, |ui| {
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 48.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        match &channel {
                            Some(ch) => {
                                ui.label(
                                    RichText::new(format!("# {}", ch.name))
                                        .strong()
                                        .size(15.5)
                                        .color(TEXT_STRONG),
                                );
                                if let Some(topic) = ch.topic.as_deref().filter(|topic| !topic.trim().is_empty()) {
                                    ui.add_space(6.0);
                                    ui.label(RichText::new(short_text(topic, 70)).small().color(TEXT_MUTED));
                                }
                            }
                            None => {
                                ui.label(RichText::new("Azure").strong().size(15.5).color(TEXT_STRONG));
                                ui.add_space(6.0);
                                ui.label(RichText::new("Select a channel to start").small().color(TEXT_MUTED));
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            status_pill(ui, &self.conn);
                        });
                    },
                );
            });

        // Notice and error banners
        self.show_banners_inside(ui);

        // Composer (bottom)
        if let Some(ch) = &channel {
            let channel_id = ch.id.clone();
            let channel_name = ch.name.clone();
            egui::TopBottomPanel::bottom("azure_composer")
                .frame(
                    egui::Frame::none()
                        .fill(BG_CHAT)
                        .inner_margin(Margin { left: 16.0, right: 16.0, top: 2.0, bottom: 8.0 }),
                )
                .show_inside(ui, |ui| {
                    self.composer_ui(ui, &channel_id, &channel_name);
                });
        }

        // Message list (fills the rest)
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG_CHAT))
            .show_inside(ui, |ui| {
                if channel.is_none() {
                    ui.add_space(80.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Pick a server and a channel to read messages.")
                                .size(14.0)
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Only the open channel is loaded, so Azure stays light.")
                                .small()
                                .color(TEXT_MUTED),
                        );
                    });
                } else if self.messages_loading {
                    ui.add_space(70.0);
                    ui.vertical_centered(|ui| {
                        ui.spinner();
                        ui.add_space(8.0);
                        ui.label(RichText::new("Loading messages...").color(TEXT_MUTED));
                    });
                } else if self.messages.is_empty() {
                    ui.add_space(70.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("No messages yet.").color(TEXT_MUTED));
                        ui.add_space(4.0);
                        ui.label(RichText::new("Say hello below.").small().color(TEXT_MUTED));
                    });
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("azure_messages")
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.add_space(6.0);
                            let mut last_day = String::new();
                            for message in &self.messages {
                                let day = day_label(&message.timestamp);
                                if !day.is_empty() && day != last_day {
                                    date_divider(ui, &day);
                                    last_day = day;
                                }
                                message_row(ui, message);
                            }
                            ui.add_space(8.0);
                        });
                }
            });
    }

    fn current_channel(&self) -> Option<Channel> {
        let id = self.selected_channel.as_ref()?;
        self.channels.iter().find(|channel| &channel.id == id).cloned()
    }

    fn show_banners_inside(&mut self, ui: &mut Ui) {
        if self.notice.is_none() && self.error.is_none() {
            return;
        }
        let notice = self.notice.clone();
        let error = self.error.clone();
        let mut dismiss_notice = false;
        let mut dismiss_error = false;

        egui::TopBottomPanel::top("azure_banner")
            .frame(
                egui::Frame::none()
                    .fill(BG_CHAT)
                    .inner_margin(Margin { left: 16.0, right: 16.0, top: 4.0, bottom: 6.0 }),
            )
            .show_inside(ui, |ui| {
                if let Some(text) = notice {
                    egui::Frame::none()
                        .fill(Color32::from_rgb(0x3d, 0x34, 0x1f))
                        .rounding(7.0)
                        .inner_margin(Margin::same(9.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("NOTICE").strong().size(10.5).color(Color32::from_rgb(0xfe, 0xe7, 0x5c)));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.small_button("Dismiss").clicked() {
                                            dismiss_notice = true;
                                        }
                                    });
                                });
                                ui.label(RichText::new(text).size(12.5).color(Color32::from_rgb(0xf5, 0xe6, 0xb8)));
                            });
                        });
                    ui.add_space(4.0);
                }
                if let Some(text) = error {
                    egui::Frame::none()
                        .fill(Color32::from_rgb(0x45, 0x22, 0x25))
                        .rounding(7.0)
                        .inner_margin(Margin::same(9.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("ERROR").strong().size(10.5).color(Color32::from_rgb(0xff, 0xb3, 0xb8)));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.small_button("Dismiss").clicked() {
                                            dismiss_error = true;
                                        }
                                    });
                                });
                                ui.label(RichText::new(text).size(12.5).color(Color32::from_rgb(0xff, 0xd4, 0xd6)));
                            });
                        });
                }
            });

        if dismiss_notice {
            self.notice = None;
        }
        if dismiss_error {
            self.error = None;
        }
    }

    fn composer_ui(&mut self, ui: &mut Ui, channel_id: &str, channel_name: &str) {
        let mut send_now = false;
        ui.add_space(4.0);
        egui::Frame::none()
            .fill(BG_INPUT)
            .rounding(8.0)
            .inner_margin(Margin { left: 12.0, right: 8.0, top: 7.0, bottom: 7.0 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let enter = ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                    let hint = format!("Message #{}", channel_name);
                    let response = ui.add(
                        egui::TextEdit::multiline(&mut self.draft)
                            .hint_text(hint)
                            .desired_rows(1)
                            .desired_width(f32::INFINITY)
                            .frame(false)
                            .char_limit(MAX_MESSAGE_LEN),
                    );
                    if self.focus_draft {
                        response.request_focus();
                        self.focus_draft = false;
                    }
                    if enter && response.has_focus() {
                        send_now = true;
                    }
                    ui.add_space(4.0);
                    let sending = self.in_flight_send.is_some();
                    let can_send = !sending && !self.draft.trim().is_empty();
                    let label = if sending { "Sending..." } else { "Send" };
                    let button = egui::Button::new(RichText::new(label).color(Color32::WHITE).size(13.5))
                        .fill(if can_send { BLURPLE } else { Color32::from_rgb(0x47, 0x49, 0x50) })
                        .stroke(Stroke::NONE)
                        .rounding(6.0)
                        .min_size(vec2(66.0, 30.0));
                    if ui.add_enabled(can_send, button).clicked() {
                        send_now = true;
                    }
                });
            });
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Enter sends - Shift+Enter adds a new line").small().color(TEXT_MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let count = self.draft.chars().count();
                if count > 1800 {
                    ui.label(
                        RichText::new(format!("{count}/{MAX_MESSAGE_LEN}"))
                            .small()
                            .color(if count >= MAX_MESSAGE_LEN { Color32::from_rgb(0xff, 0x8a, 0x8e) } else { TEXT_MUTED }),
                    );
                }
            });
        });
        ui.add_space(2.0);
        if send_now {
            self.send_draft(channel_id);
        }
    }

    // -----------------------------------------------------------------------
    // Settings panel
    // -----------------------------------------------------------------------

    fn show_settings_panel(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG_CHAT))
            .show(ctx, |ui| {
                egui::TopBottomPanel::top("azure_settings_header")
                    .exact_height(48.0)
                    .frame(
                        egui::Frame::none()
                            .fill(BG_CHAT)
                            .inner_margin(Margin { left: 18.0, right: 18.0, top: 0.0, bottom: 0.0 }),
                    )
                    .show_inside(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), 48.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                let back = egui::Button::new(RichText::new("< Back to chat").color(TEXT_NORMAL))
                                    .fill(BG_INPUT)
                                    .stroke(Stroke::NONE)
                                    .rounding(6.0);
                                if ui.add(back).clicked() {
                                    self.view = MainView::Chat;
                                }
                                ui.add_space(8.0);
                                ui.label(RichText::new("Settings").strong().size(17.0).color(TEXT_STRONG));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(RichText::new("Saved automatically").small().color(TEXT_MUTED));
                                });
                            },
                        );
                    });

                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(BG_CHAT))
                    .show_inside(ui, |ui| {
                        self.settings_body(ui);
                    });
            });
    }

    fn settings_body(&mut self, ui: &mut Ui) {
        let mut do_logout = false;

        if let Some(err) = self.error.clone() {
            let mut dismiss = false;
            egui::Frame::none()
                .fill(Color32::from_rgb(0x45, 0x22, 0x25))
                .rounding(7.0)
                .inner_margin(Margin::same(9.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("ERROR").strong().size(10.5).color(Color32::from_rgb(0xff, 0xb3, 0xb8)));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("Dismiss").clicked() {
                                    dismiss = true;
                                }
                            });
                        });
                        ui.label(RichText::new(err).size(12.5).color(Color32::from_rgb(0xff, 0xd4, 0xd6)));
                    });
                });
            ui.add_space(4.0);
            if dismiss {
                self.error = None;
            }
        }

        egui::ScrollArea::vertical()
            .id_salt("azure_settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    let total = ui.available_width();
                    let side = ((total - 720.0) * 0.5).max(8.0);
                    ui.add_space(side);
                    ui.vertical(|ui| {
                        ui.set_width((total - side * 2.0).clamp(280.0, 720.0));

                        // ---------------- Game presence ----------------
                        section_heading(ui, "GAME PRESENCE");
                        let mut presence_changed = false;
                        let mut add_running: Option<String> = None;
                        let mut remove_rule: Option<usize> = None;
                        let detected = self.active_game.clone().unwrap_or_else(|| "none".to_string());
                        let detected_color = if self.active_game.is_some() {
                            GREEN
                        } else {
                            TEXT_MUTED
                        };
                        let existing: HashSet<String> = self.config.game_rules.iter().map(|rule| rule.exe.clone()).collect();
                        let filter = self.app_filter.trim().to_ascii_lowercase();

                        egui::Frame::none()
                            .fill(BG_SIDEBAR)
                            .rounding(10.0)
                            .inner_margin(Margin::same(16.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.vertical(|ui| {
                                    if ui
                                        .checkbox(
                                            &mut self.config.presence_enabled,
                                            RichText::new("Show \"Playing <game>\" on my Discord account").color(TEXT_NORMAL),
                                        )
                                        .changed()
                                    {
                                        presence_changed = true;
                                    }
                                    ui.label(
                                        RichText::new(format!("Detected game now: {detected}"))
                                            .small()
                                            .color(detected_color),
                                    );
                                    ui.add_space(10.0);

                                    ui.label(RichText::new("Add a running app as a game").strong().color(TEXT_NORMAL));
                                    ui.label(
                                        RichText::new(
                                            "Start your game, find its process in the list, then click Add as game. Edit the name below to change what Discord shows after \"Playing\".",
                                        )
                                        .small()
                                        .color(TEXT_MUTED),
                                    );
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.app_filter)
                                                .hint_text("Filter running apps...")
                                                .desired_width(200.0),
                                        );
                                        ui.add_space(4.0);
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.custom_exe)
                                                .hint_text("or type an .exe name")
                                                .desired_width(190.0),
                                        );
                                        let add_clicked = ui
                                            .add(
                                                egui::Button::new(RichText::new("Add").color(Color32::WHITE))
                                                    .fill(BLURPLE)
                                                    .stroke(Stroke::NONE)
                                                    .rounding(5.0),
                                            )
                                            .clicked();
                                        if add_clicked {
                                            let exe = normalize_exe(&self.custom_exe);
                                            if !exe.is_empty() {
                                                self.add_game(&exe);
                                                self.custom_exe.clear();
                                                presence_changed = true;
                                            }
                                        }
                                    });

                                    egui::Frame::none()
                                        .fill(BG_INPUT)
                                        .rounding(6.0)
                                        .inner_margin(Margin::same(8.0))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            egui::ScrollArea::vertical()
                                                .id_salt("azure_running_apps")
                                                .max_height(150.0)
                                                .auto_shrink([false, false])
                                                .show(ui, |ui| {
                                                    let mut shown = 0usize;
                                                    for app in &self.running_apps {
                                                        let exe = normalize_exe(app);
                                                        if exe.is_empty() || existing.contains(&exe) {
                                                            continue;
                                                        }
                                                        if !filter.is_empty() && !exe.contains(&filter) {
                                                            continue;
                                                        }
                                                        shown += 1;
                                                        ui.horizontal(|ui| {
                                                            ui.label(
                                                                RichText::new(app.as_str())
                                                                    .monospace()
                                                                    .size(12.5)
                                                                    .color(TEXT_NORMAL),
                                                            );
                                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                if ui.small_button("Add as game").clicked() {
                                                                    add_running = Some(exe.clone());
                                                                }
                                                            });
                                                        });
                                                    }
                                                    if shown == 0 {
                                                        let msg = if self.running_apps.is_empty() {
                                                            "Waiting for the first app scan...".to_string()
                                                        } else if filter.is_empty() {
                                                            "Every running app is already in your list. Start another game, or type its .exe name above.".to_string()
                                                        } else {
                                                            format!("No new running app matches \"{filter}\". Clear the filter or type the .exe name above.")
                                                        };
                                                        ui.label(RichText::new(msg).small().color(TEXT_MUTED));
                                                    }
                                                });
                                        });

                                    if let Some(exe) = add_running {
                                        if self.add_game(&exe) {
                                            presence_changed = true;
                                        }
                                    }

                                    ui.add_space(10.0);
                                    ui.label(
                                        RichText::new(format!("Your games ({})", self.config.game_rules.len()))
                                            .strong()
                                            .color(TEXT_NORMAL),
                                    );
                                    ui.label(
                                        RichText::new("Tick the apps that count as games. Only the first running, ticked app is shown on Discord.")
                                            .small()
                                            .color(TEXT_MUTED),
                                    );
                                    ui.add_space(4.0);
                                    egui::Frame::none()
                                        .fill(BG_INPUT)
                                        .rounding(6.0)
                                        .inner_margin(Margin::same(8.0))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            egui::ScrollArea::vertical()
                                                .id_salt("azure_game_rules")
                                                .max_height(220.0)
                                                .auto_shrink([false, false])
                                                .show(ui, |ui| {
                                                    if self.config.game_rules.is_empty() {
                                                        ui.label(
                                                            RichText::new("No games yet. Add one from the list above.")
                                                                .small()
                                                                .color(TEXT_MUTED),
                                                        );
                                                    }
                                                    for (index, rule) in self.config.game_rules.iter_mut().enumerate() {
                                                        ui.push_id(index, |ui| {
                                                            ui.horizontal(|ui| {
                                                                if ui.checkbox(&mut rule.enabled, "").changed() {
                                                                    presence_changed = true;
                                                                }
                                                                if ui
                                                                    .add(
                                                                        egui::TextEdit::singleline(&mut rule.name)
                                                                            .desired_width(190.0)
                                                                            .char_limit(64),
                                                                    )
                                                                    .changed()
                                                                {
                                                                    presence_changed = true;
                                                                }
                                                                ui.label(
                                                                    RichText::new(short_text(&rule.exe, 26))
                                                                        .small()
                                                                        .color(TEXT_MUTED),
                                                                );
                                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                    if ui.small_button("Remove").clicked() {
                                                                        remove_rule = Some(index);
                                                                    }
                                                                });
                                                            });
                                                        });
                                                    }
                                                });
                                        });
                                    if let Some(index) = remove_rule {
                                        if index < self.config.game_rules.len() {
                                            self.config.game_rules.remove(index);
                                            presence_changed = true;
                                        }
                                    }
                                });
                            });

                        if presence_changed {
                            self.persist();
                            self.push_presence_config();
                        }
                        ui.add_space(12.0);

                        // ---------------- Notifications ----------------
                        section_heading(ui, "NOTIFICATIONS");
                        let mut sound_changed = false;
                        egui::Frame::none()
                            .fill(BG_SIDEBAR)
                            .rounding(10.0)
                            .inner_margin(Margin::same(16.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.vertical(|ui| {
                                    if ui
                                        .checkbox(
                                            &mut self.config.notification_sound,
                                            RichText::new("Play a short Windows sound for new unread messages").color(TEXT_NORMAL),
                                        )
                                        .changed()
                                    {
                                        sound_changed = true;
                                    }
                                    ui.label(
                                        RichText::new(
                                            "The sound plays when a message arrives in a channel you are not reading. Unread counts appear next to the channel and on the server icon.",
                                        )
                                        .small()
                                        .color(TEXT_MUTED),
                                    );
                                    ui.add_space(4.0);
                                    let test = egui::Button::new(RichText::new("Test sound").color(TEXT_NORMAL))
                                        .fill(BG_INPUT)
                                        .stroke(Stroke::NONE)
                                        .rounding(5.0);
                                    if ui.add(test).clicked() {
                                        game::play_notification_sound();
                                    }
                                });
                            });
                        if sound_changed {
                            self.persist();
                        }
                        ui.add_space(12.0);

                        // ---------------- Appearance ----------------
                        section_heading(ui, "APPEARANCE");
                        egui::Frame::none()
                            .fill(BG_SIDEBAR)
                            .rounding(10.0)
                            .inner_margin(Margin::same(16.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Theme: Dark").strong().color(TEXT_NORMAL));
                                    ui.label(
                                        RichText::new("Azure uses one dark Discord-style theme to stay light and fast.")
                                            .small()
                                            .color(TEXT_MUTED),
                                    );
                                });
                            });
                        ui.add_space(12.0);

                        // ---------------- Account ----------------
                        section_heading(ui, "ACCOUNT");
                        egui::Frame::none()
                            .fill(BG_SIDEBAR)
                            .rounding(10.0)
                            .inner_margin(Margin::same(16.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.vertical(|ui| {
                                    if let Some(user) = &self.user {
                                        let name = user.display_name().to_string();
                                        let username = user.username.clone();
                                        ui.label(RichText::new(name).strong().size(15.0).color(TEXT_STRONG));
                                        ui.label(
                                            RichText::new(format!("@{} - logged in with {}", username, self.active_kind.label()))
                                                .small()
                                                .color(TEXT_MUTED),
                                        );
                                    } else {
                                        ui.label(RichText::new("Not logged in").color(TEXT_MUTED));
                                    }
                                    let token_note = if self.remember_token {
                                        "Token is saved in config.json on this PC."
                                    } else {
                                        "Token is not saved on this PC."
                                    };
                                    ui.label(RichText::new(token_note).small().color(TEXT_MUTED));
                                    ui.add_space(6.0);
                                    let logout = egui::Button::new(RichText::new("Log out").color(Color32::WHITE))
                                        .fill(Color32::from_rgb(0xda, 0x37, 0x3e))
                                        .stroke(Stroke::NONE)
                                        .rounding(5.0);
                                    if ui.add(logout).clicked() {
                                        do_logout = true;
                                    }
                                });
                            });
                        ui.add_space(12.0);

                        // ---------------- About ----------------
                        section_heading(ui, "ABOUT");
                        egui::Frame::none()
                            .fill(BG_SIDEBAR)
                            .rounding(10.0)
                            .inner_margin(Margin::same(16.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Azure").strong().size(18.0).color(TEXT_STRONG));
                                        ui.label(RichText::new(format!("v{APP_VERSION}")).small().color(TEXT_MUTED));
                                    });
                                    ui.label(RichText::new("Made by frz").strong().color(BLURPLE_LIGHT));
                                    ui.label(
                                        RichText::new(
                                            "A light Discord client in Rust. No Electron and no web view. Only the open channel is kept in memory, up to 200 messages.",
                                        )
                                        .small()
                                        .color(TEXT_MUTED),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(format!("Config file: {}", Config::path().display()))
                                            .small()
                                            .color(TEXT_MUTED),
                                    );
                                });
                            });
                        ui.add_space(24.0);
                    });
                });
            });

        if do_logout {
            self.perform_logout();
        }
    }

    // -----------------------------------------------------------------------
    // Frame update and event pump
    // -----------------------------------------------------------------------

    fn drain_events(&mut self) {
        while let Ok(event) = self.evt_rx.try_recv() {
            self.handle_event(event);
        }
    }
}

impl eframe::App for AzureApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Track focus so messages in the open channel still count as unread and
        // play the sound while Azure is in the background.
        let now_focused = ctx.input(|input| input.viewport().focused.unwrap_or(true));
        if now_focused && !self.window_focused {
            if let Some(channel_id) = self.selected_channel.clone() {
                self.unread_channels.remove(&channel_id);
            }
        }
        self.window_focused = now_focused;

        self.drain_events();

        match self.screen {
            Screen::Login => self.show_login(ctx),
            Screen::Main => {
                if let Some(guild_id) = self.show_server_rail(ctx) {
                    self.select_guild(guild_id);
                }
                match self.show_channel_sidebar(ctx) {
                    SidebarAction::None => {}
                    SidebarAction::SelectChannel(channel_id) => self.select_channel(channel_id),
                    SidebarAction::OpenSettings => {
                        self.view = MainView::Settings;
                        self.error = None;
                    }
                }
                match self.view {
                    MainView::Chat => self.show_chat_panel(ctx),
                    MainView::Settings => self.show_settings_panel(ctx),
                }
            }
        }

        // Keeps spinners, connection status and the game detector responsive
        // without busy-looping.
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

// ---------------------------------------------------------------------------
// Style and small custom-painted widgets
// ---------------------------------------------------------------------------

fn configure_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_CHAT;
    visuals.window_fill = BG_SIDEBAR;
    visuals.extreme_bg_color = Color32::from_rgb(0x1e, 0x1f, 0x22);
    visuals.faint_bg_color = Color32::from_rgb(0x35, 0x37, 0x3d);
    visuals.code_bg_color = Color32::from_rgb(0x2b, 0x2d, 0x31);
    visuals.window_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x3a, 0x3c, 0x43));
    visuals.selection.bg_fill = BG_SELECTED;
    visuals.selection.stroke = Stroke::new(1.0_f32, TEXT_STRONG);
    visuals.hyperlink_color = LINK;
    visuals.override_text_color = Some(TEXT_NORMAL);

    visuals.widgets.noninteractive.bg_fill = BG_CHAT;
    visuals.widgets.noninteractive.weak_bg_fill = BG_CHAT;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_NORMAL);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x3f, 0x41, 0x47));
    visuals.widgets.noninteractive.rounding = 6.0.into();

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(0x4e, 0x50, 0x58);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x4e, 0x50, 0x58);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_NORMAL);
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.rounding = 5.0.into();

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x5d, 0x60, 0x69);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x5d, 0x60, 0x69);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_STRONG);
    visuals.widgets.hovered.bg_stroke = Stroke::NONE;
    visuals.widgets.hovered.rounding = 5.0.into();

    visuals.widgets.active.bg_fill = Color32::from_rgb(0x6a, 0x6d, 0x78);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(0x6a, 0x6d, 0x78);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT_STRONG);
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals.widgets.active.rounding = 5.0.into();

    visuals.widgets.open.bg_fill = Color32::from_rgb(0x5d, 0x60, 0x69);
    visuals.widgets.open.weak_bg_fill = Color32::from_rgb(0x5d, 0x60, 0x69);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_STRONG);
    visuals.widgets.open.bg_stroke = Stroke::NONE;
    visuals.widgets.open.rounding = 5.0.into();

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(9.0, 4.0);
    style.spacing.interact_size.y = 28.0;
    style.text_styles = [
        (egui::TextStyle::Body, FontId::new(14.0, egui::FontFamily::Proportional)),
        (egui::TextStyle::Button, FontId::new(13.5, egui::FontFamily::Proportional)),
        (egui::TextStyle::Small, FontId::new(11.5, egui::FontFamily::Proportional)),
        (egui::TextStyle::Heading, FontId::new(20.0, egui::FontFamily::Proportional)),
        (egui::TextStyle::Monospace, FontId::new(13.0, egui::FontFamily::Monospace)),
    ]
    .into();
    ctx.set_style(style);
}

fn hash_id(id: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn color_for_id(id: &str) -> Color32 {
    AVATAR_COLORS[(hash_id(id) as usize) % AVATAR_COLORS.len()]
}

fn initials(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() {
        return "?".to_string();
    }
    let mut out = String::new();
    if words.len() >= 2 {
        for word in words.iter().take(2) {
            if let Some(ch) = word.chars().next() {
                out.extend(ch.to_uppercase());
            }
        }
    } else {
        for ch in words[0].chars().take(2) {
            out.extend(ch.to_uppercase());
        }
    }
    out
}

fn avatar_circle(ui: &mut Ui, name: &str, id: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let painter = ui.painter();
    painter.circle_filled(rect.center(), size / 2.0, color_for_id(id));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        initials(name),
        FontId::proportional((size * 0.38).max(10.0)),
        Color32::WHITE,
    );
}

fn rail_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 2.0), Sense::hover());
    let painter = ui.painter();
    painter.line_segment(
        [
            pos2(rect.left() + 20.0, rect.center().y),
            pos2(rect.right() - 20.0, rect.center().y),
        ],
        Stroke::new(1.0_f32, Color32::from_rgb(0x35, 0x37, 0x3c)),
    );
}

fn server_button(ui: &mut Ui, guild: &Guild, selected: bool, unread: u32) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 52.0), Sense::click());
    let center = pos2(rect.center().x, rect.center().y);
    let painter = ui.painter();

    // Discord-style selection / unread pill on the left edge.
    if selected {
        painter.rect_filled(
            Rect::from_min_size(pos2(0.0, center.y - 18.0), vec2(4.0, 36.0)),
            2.0,
            TEXT_STRONG,
        );
    } else if response.hovered() || unread > 0 {
        let height = if response.hovered() { 20.0 } else { 8.0 };
        painter.rect_filled(
            Rect::from_min_size(pos2(0.0, center.y - height / 2.0), vec2(4.0, height)),
            2.0,
            TEXT_STRONG,
        );
    }

    let color = color_for_id(&guild.id);
    let size = 46.0;
    let icon_rect = Rect::from_center_size(center, vec2(size, size));
    let rounding = if selected || response.hovered() { 15.0 } else { 23.0 };
    if selected {
        painter.rect_filled(icon_rect.expand(2.0), 17.0, TEXT_STRONG);
    }
    painter.rect_filled(icon_rect, rounding, color);
    painter.text(
        center,
        Align2::CENTER_CENTER,
        initials(&guild.name),
        FontId::proportional(17.0),
        Color32::WHITE,
    );

    if unread > 0 {
        let badge_text = if unread > 99 { "99+".to_string() } else { unread.to_string() };
        let badge_width = if badge_text.len() > 2 { 28.0 } else { 20.0 };
        let badge_rect = Rect::from_min_size(
            pos2(rect.right() - badge_width - 1.0, rect.top() + 5.0),
            vec2(badge_width, 18.0),
        );
        painter.rect_filled(badge_rect, 9.0, RED);
        painter.text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            badge_text.as_str(),
            FontId::proportional(10.5),
            Color32::WHITE,
        );
    }

    response.on_hover_text(guild.name.as_str()).clicked()
}

fn channel_row(ui: &mut Ui, channel: &Channel, selected: bool, unread: u32) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click());
    let painter = ui.painter();

    if selected {
        painter.rect_filled(rect.shrink2(vec2(4.0, 1.0)), 6.0, BG_SELECTED);
    } else if response.hovered() {
        painter.rect_filled(rect.shrink2(vec2(4.0, 1.0)), 6.0, Color32::from_rgb(0x35, 0x37, 0x3d));
    }

    let center_y = rect.center().y;
    let text_color = if selected || unread > 0 { TEXT_STRONG } else { TEXT_MUTED };
    let clipped = painter.with_clip_rect(rect);
    clipped.text(
        pos2(rect.left() + 19.0, center_y),
        Align2::CENTER_CENTER,
        "#",
        FontId::proportional(18.0),
        if selected || unread > 0 { TEXT_NORMAL } else { Color32::from_rgb(0x6d, 0x73, 0x7d) },
    );

    let badge_space = if unread > 0 { 34.0 } else { 10.0 };
    let name_max = (((rect.right() - badge_space - (rect.left() + 34.0)) / 8.0) as usize).clamp(6, 30);
    clipped.text(
        pos2(rect.left() + 34.0, center_y),
        Align2::LEFT_CENTER,
        short_text(&channel.name, name_max),
        FontId::proportional(14.5),
        text_color,
    );

    if unread > 0 {
        let badge_text = if unread > 99 { "99+".to_string() } else { unread.to_string() };
        let badge_width = if badge_text.len() > 2 { 28.0 } else { 20.0 };
        let badge_rect = Rect::from_min_size(
            pos2(rect.right() - badge_width - 8.0, center_y - 9.0),
            vec2(badge_width, 18.0),
        );
        clipped.rect_filled(badge_rect, 9.0, RED);
        clipped.text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            badge_text.as_str(),
            FontId::proportional(10.5),
            Color32::WHITE,
        );
    }

    response.on_hover_text(format!("#{}", channel.name)).clicked()
}

fn date_divider(ui: &mut Ui, label: &str) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    let painter = ui.painter();
    let center_y = rect.center().y;
    let galley = painter.layout_no_wrap(label.to_string(), FontId::proportional(11.5), TEXT_MUTED);
    let text_width = galley.size().x;
    let center_x = rect.center().x;
    let gap = text_width / 2.0 + 12.0;
    let line_color = Color32::from_rgb(0x3f, 0x41, 0x47);
    painter.line_segment(
        [pos2(rect.left() + 12.0, center_y), pos2(center_x - gap, center_y)],
        Stroke::new(1.0_f32, line_color),
    );
    painter.line_segment(
        [pos2(center_x + gap, center_y), pos2(rect.right() - 12.0, center_y)],
        Stroke::new(1.0_f32, line_color),
    );
    painter.galley(
        pos2(center_x - text_width / 2.0, center_y - galley.size().y / 2.0),
        galley,
        TEXT_MUTED,
    );
}

fn status_pill(ui: &mut Ui, conn: &ConnectionStatus) {
    let (label, fg, bg) = match conn {
        ConnectionStatus::Connected => ("Connected", GREEN, Color32::from_rgb(0x21, 0x3a, 0x2a)),
        ConnectionStatus::Connecting => ("Connecting...", YELLOW, Color32::from_rgb(0x3d, 0x38, 0x20)),
        ConnectionStatus::Reconnecting { .. } => ("Reconnecting...", YELLOW, Color32::from_rgb(0x3d, 0x38, 0x20)),
        ConnectionStatus::Offline => ("Offline", Color32::from_rgb(0xff, 0x8a, 0x8e), Color32::from_rgb(0x42, 0x25, 0x2a)),
    };
    egui::Frame::none()
        .fill(bg)
        .rounding(10.0)
        .inner_margin(Margin::symmetric(9.0, 3.0))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(11.5).color(fg));
        });
}

fn badge(ui: &mut Ui, text: &str) {
    egui::Frame::none()
        .fill(BLURPLE)
        .rounding(4.0)
        .inner_margin(Margin::symmetric(4.0, 1.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.label(RichText::new(text).size(10.0).color(Color32::WHITE));
        });
}

fn section_heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).strong().size(11.0).color(TEXT_MUTED));
    ui.add_space(3.0);
}

fn message_row(ui: &mut Ui, message: &Message) {
    let author_name = message.author.display_name().to_string();
    let author_color = color_for_id(&message.author.id);
    let time = format_time(&message.timestamp);

    ui.add_space(3.0);
    ui.horizontal_top(|ui| {
        avatar_circle(ui, &author_name, &message.author.id, 36.0);
        ui.add_space(2.0);
        ui.vertical(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(author_name.as_str()).strong().color(author_color).size(14.5));
                if message.author.bot == Some(true) || message.webhook_id.is_some() {
                    badge(ui, "BOT");
                }
                if !time.is_empty() {
                    ui.label(RichText::new(time).small().color(TEXT_MUTED));
                }
                if message.edited_timestamp.is_some() {
                    ui.label(RichText::new("(edited)").small().color(TEXT_MUTED));
                }
            });

            // Reply preview
            if let Some(reply) = &message.referenced_message {
                let reply_text = resolve_content(&reply.content, &reply.mentions);
                let preview = if reply_text.trim().is_empty() {
                    "Replying to an earlier message".to_string()
                } else {
                    format!(
                        "Replying to {}: {}",
                        reply.author.display_name(),
                        short_text(&reply_text, 80)
                    )
                };
                ui.label(RichText::new(preview).small().color(TEXT_MUTED));
            } else if message.kind == 19 {
                ui.label(RichText::new("Replying to an earlier message").small().color(TEXT_MUTED));
            }

            // Content with light markdown
            if !message.content.is_empty() {
                let resolved = resolve_content(&message.content, &message.mentions);
                let mut job = content_job(&resolved, TEXT_NORMAL, 14.5);
                job.wrap.max_width = ui.available_width().max(140.0);
                ui.add(egui::Label::new(job));
            }

            // Attachments (names only: no images are downloaded, so RAM stays low)
            for attachment in &message.attachments {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Attachment").small().color(TEXT_MUTED));
                    ui.label(
                        RichText::new(short_text(&attachment.filename, 64))
                            .size(13.0)
                            .color(LINK),
                    );
                });
            }

            if message.content.is_empty() && message.attachments.is_empty() {
                let placeholder = if message.kind == 7 {
                    "Member joined the server."
                } else if message.kind == 6 {
                    "Pinned a message."
                } else {
                    "(no text)"
                };
                ui.label(RichText::new(placeholder).italics().small().color(TEXT_MUTED));
            }
        });
    });
    ui.add_space(2.0);
}
