# Azure

A light, fast Discord client for Windows 11, written in Rust with `egui` / `eframe`.
No Electron, no web view, no JavaScript UI. Made by frz.

![Azure icon](assets/icon.png)

## What it does

- **Login**: bot token by default (safe). User token login is also possible, with a clear
  warning that Discord's rules forbid it and that the account can be banned.
  The token is saved in `%APPDATA%\Azure\config.json` (only if "Remember token on this PC" is on).
- **Servers and channels**: server rail on the left, text channels for the chosen server,
  lazy-loaded one server at a time.
- **Messages**: read the last 50 messages of a channel, send messages, real-time updates
  over the Discord gateway (websocket v10), light Discord markdown, replies and attachment names.
- **Unread markers**: red counts on channels and server icons (counted while Azure is open;
  the open channel also counts when the Azure window is in the background).
- **Game presence**: detects running `.exe` files on Windows (Toolhelp process snapshot),
  lets you pick which apps count as games and shows `Playing <game>` on Discord.
  A few popular games are pre-selected; you can add any running app and rename it.
- **Settings**: dark Discord-style theme, saved settings, game rules, notification sound
  (short Windows system sound for new unread messages), account info and About ("Made by frz").
- **Low memory**: no web view, only the open channel is kept (max 200 messages), no images
  or avatars downloaded (initials in colored circles), game scan every 4 seconds.
- **Icon**: the attached gamepad icon is used in the window/taskbar (embedded in the exe)
  and in the installer. Source artwork is in `assets/icon.png`, multi-size `assets/icon.ico`.

Not included (to stay small): DMs, threads, reactions, voice, image previews, editing or
deleting messages, server member list, multi-account support.

## Run it on Windows 11

### 1. Install the tools (once)

1. Install Rust from <https://rustup.rs> (default MSVC toolchain).
2. Install **Visual Studio Build Tools** with **Desktop development with C++**
   (needed by the Rust linker). The Visual Studio Installer is free.
3. For the installer only: install **Inno Setup 6** from <https://jrsoftware.org/isdl.php>.

### 2. Start Azure

Open PowerShell in the Azure folder:

```powershell
cargo run --release
```

The first build downloads crates and takes a few minutes. Later starts are quick.

Or build the exe and installer:

```powershell
cargo build --release                 # target\release\azure.exe
.\scripts\build-installer.ps1         # dist\Azure-Setup.exe (needs Inno Setup 6)
```

Double-click `dist\Azure-Setup.exe` to install. The icon is embedded in `azure.exe`, so the
window, taskbar button, Start menu and desktop shortcut all show the gamepad icon.

### 3. Make a bot token (recommended)

1. Go to <https://discord.com/developers/applications>, click **New Application**, name it.
2. Open **Bot**, click **Reset Token**, copy the token.
3. On the same Bot page, turn on **Message Content Intent** under Privileged Gateway Intents.
   (Without it, Azure still connects but server messages can have no text. Azure shows a notice.)
4. Open **OAuth2 -> URL Generator**, tick `bot`, then tick these permissions:
   `View Channels`, `Read Message History`, `Send Messages`. Open the generated URL and
   invite the bot to your server.
5. Start Azure, keep **Bot token (recommended, safe)**, paste the token, click **Login**.

If the bot cannot read or send in a channel, check its channel permissions.

### 4. User token (not recommended)

Choose **User token** to log in as yourself. Azure shows a red warning: Discord's Terms of
Service forbid user tokens in third-party clients, and using one can get the account banned.
Use it only if you accept that risk.

### 5. Show "Playing <game>"

1. Start your game.
2. In Azure open **Settings -> Game presence**.
3. Find the game's process in the "running apps" list and click **Add as game**.
   Or type the `.exe` name (for example `javaw.exe` for modded Minecraft) and click **Add**.
4. Edit the display name in **Your games** and keep its checkbox ticked.
5. **Detected game now** shows the active game. Discord then shows `Playing <name>`.

For a normal Discord account, turn on **Activity Status** in Discord's settings or the
presence stays private. A bot's presence is visible in the member list of servers it is in.
If several ticked games run at once, the first ticked one in the list wins.

## Settings and files

- Config: `%APPDATA%\Azure\config.json` (token if remembered, token type, game rules,
  presence switch, notification sound switch).
- App icon: window and taskbar from `assets/icon-256.png` (embedded in the exe); file
  explorer, shortcuts and installer from `assets/icon.ico` (embedded by `build.rs` and
  referenced by `installer/azure.iss`).
- `python tools/make_icon.py` rebuilds all PNG/ICO files from the artwork script.
  If you have the exact attached PNG, run `python tools/make_icon.py --from path\to\attached_icon.png`
  to pack that picture into all icon files instead, then rebuild.

## Light build

`Cargo.toml` uses `eframe` with only the `glow` renderer and default fonts, `rustls`
(no OpenSSL), and a size-focused release profile (`opt-level = "s"`, LTO, strip, panic abort).
The message cache is capped at 200 messages and filtered events for other channels are
dropped right away.

## Checks

- `cargo check` (Linux host) passes.
- `cargo check --target x86_64-pc-windows-gnu` type-checks the Windows-only process
  detection and sound code when a MinGW-w64 C toolchain is installed.
- Unit tests cover game-rule matching and exe-name helpers: `cargo test`.

## Notes from the build machine

The build machine is Linux, so Azure was **not run** on Windows there: no real Discord
login, gateway session, presence update or RAM measurement was done, and the Inno Setup
installer was not compiled (Inno Setup runs on Windows).

What was checked there: `cargo check`, `cargo test` (3 tests), a Windows cross check
(`cargo check --target x86_64-pc-windows-gnu`), and a full Windows debug link that
embedded the icon and version resource in `azure.exe`.

Run `cargo run --release` or `dist\Azure-Setup.exe` on the Windows 11 laptop and check
Task Manager for the memory number.
