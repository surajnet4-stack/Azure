//! Saved settings, game rules and the small helpers that both the UI and the
//! network worker use.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const APP_NAME: &str = "Azure";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Only this many messages are kept in memory for the open channel.
pub const MAX_MESSAGES: usize = 200;
pub const MAX_MESSAGE_LEN: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenKind {
    Bot,
    User,
}

impl Default for TokenKind {
    fn default() -> Self {
        Self::Bot
    }
}

impl TokenKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bot => "Bot token",
            Self::User => "User token",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameRule {
    /// Executable file name, lower case (for example `minecraft.windows.exe`).
    pub exe: String,
    /// Name Discord shows after "Playing".
    pub name: String,
    pub enabled: bool,
}

/// Popular games that are pre-selected. frz can turn them off, rename them or
/// add any other running program in Settings.
const KNOWN_GAMES: &[(&str, &str)] = &[
    ("minecraft.windows.exe", "Minecraft"),
    ("robloxplayerbeta.exe", "Roblox"),
    ("cs2.exe", "Counter-Strike 2"),
    ("gta5.exe", "Grand Theft Auto V"),
    ("rdr2.exe", "Red Dead Redemption 2"),
    ("valorant.exe", "VALORANT"),
    ("valorant-win64-shipping.exe", "VALORANT"),
    ("fortniteclient-win64-shipping.exe", "Fortnite"),
    ("league of legends.exe", "League of Legends"),
    ("overwatch.exe", "Overwatch 2"),
    ("r5apex.exe", "Apex Legends"),
    ("rocketleague.exe", "Rocket League"),
    ("forzahorizon5.exe", "Forza Horizon 5"),
    ("eldenring.exe", "ELDEN RING"),
    ("cyberpunk2077.exe", "Cyberpunk 2077"),
    ("among us.exe", "Among Us"),
    ("terraria.exe", "Terraria"),
    ("warframe.x64.exe", "Warframe"),
    ("destiny2.exe", "Destiny 2"),
    ("rainbowsix.exe", "Rainbow Six Siege"),
    ("brawlhalla.exe", "Brawlhalla"),
    ("dota2.exe", "Dota 2"),
    ("stardew valley.exe", "Stardew Valley"),
    ("gmod.exe", "Garry's Mod"),
    ("left4dead2.exe", "Left 4 Dead 2"),
    ("team fortress 2.exe", "Team Fortress 2"),
    ("tf_win64.exe", "Team Fortress 2"),
    ("cod.exe", "Call of Duty"),
];

pub fn known_rules() -> Vec<GameRule> {
    KNOWN_GAMES
        .iter()
        .map(|(exe, name)| GameRule {
            exe: (*exe).to_string(),
            name: (*name).to_string(),
            enabled: true,
        })
        .collect()
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    /// Saved Discord token. Empty when "Remember token on this PC" is off.
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub token_kind: TokenKind,
    #[serde(default = "default_true")]
    pub remember_token: bool,
    /// Master switch for "Playing <game>" presence.
    #[serde(default = "default_true")]
    pub presence_enabled: bool,
    #[serde(default = "known_rules")]
    pub game_rules: Vec<GameRule>,
    /// Play a short system beep for new unread messages.
    #[serde(default = "default_true")]
    pub notification_sound: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            token: String::new(),
            token_kind: TokenKind::Bot,
            remember_token: true,
            presence_enabled: true,
            game_rules: known_rules(),
            notification_sound: true,
        }
    }
}

impl Config {
    /// `%APPDATA%\Azure\config.json` on Windows.
    pub fn path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP_NAME)
            .join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        let mut config = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Config>(&text).ok())
            .unwrap_or_default();
        // Keep the rule list clean if the file was edited by hand.
        for rule in &mut config.game_rules {
            rule.exe = normalize_exe(&rule.exe);
            rule.name = rule.name.trim().to_string();
        }
        config.game_rules.retain(|rule| !rule.exe.is_empty());
        config
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|err| format!("{}", err))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|err| format!("{}", err))?;
        std::fs::write(&path, text).map_err(|err| format!("{}", err))
    }
}

/// Turn a path, quoted path or exe name into the lower-case file name used
/// for matching running processes.
pub fn normalize_exe(raw: &str) -> String {
    raw.trim()
        .trim_matches('"')
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

/// Make a readable game name from an exe name when none was given.
pub fn display_name_from_exe(exe: &str) -> String {
    let stem = exe
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe)
        .trim()
        .trim_end_matches(".exe")
        .trim_end_matches(".EXE");
    let mut out = String::new();
    for word in stem.split(['_', '-', ' ']).filter(|word| !word.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(&chars.as_str().to_lowercase());
        }
    }
    if out.is_empty() {
        "Game".to_string()
    } else {
        out
    }
}

/// Pick the game whose rule is enabled and whose process is running. The first
/// enabled match in the list wins.
pub fn active_game(rules: &[GameRule], running: &[String]) -> Option<String> {
    let running: BTreeSet<String> = running.iter().map(|app| app.to_ascii_lowercase()).collect();
    rules
        .iter()
        .filter(|rule| rule.enabled && !rule.name.trim().is_empty())
        .find(|rule| running.contains(&rule.exe.to_ascii_lowercase()))
        .map(|rule| rule.name.trim().to_string())
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_paths() {
        assert_eq!(normalize_exe("  \"C:\\Games\\Roblox\\RobloxPlayerBeta.exe\" "), "robloxplayerbeta.exe");
        assert_eq!(normalize_exe("C:/Games/CS2/CS2.EXE"), "cs2.exe");
    }

    #[test]
    fn picks_first_enabled_running_rule() {
        let rules = vec![
            GameRule { exe: "a.exe".into(), name: "Game A".into(), enabled: true },
            GameRule { exe: "b.exe".into(), name: "Game B".into(), enabled: false },
            GameRule { exe: "c.exe".into(), name: "Game C".into(), enabled: true },
        ];
        let running = vec!["B.EXE".to_string(), "c.exe".to_string()];
        assert_eq!(active_game(&rules, &running), Some("Game C".to_string()));
        assert_eq!(active_game(&rules, &["a.exe".to_string()]), Some("Game A".to_string()));
        assert_eq!(active_game(&rules, &["nope.exe".to_string()]), None);
    }

    #[test]
    fn makes_names_from_exe() {
        assert_eq!(display_name_from_exe("my_cool-game.exe"), "My Cool Game");
        assert_eq!(display_name_from_exe("RobloxPlayerBeta.exe"), "Robloxplayerbeta");
    }
}
