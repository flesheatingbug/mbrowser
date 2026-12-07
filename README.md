<p align="center">
  <img src="assets/banner.png" alt="mbrowser — Browse Your Way. Your Data. Your Server." width="100%">
</p>

<h1 align="center">mbrowser</h1>

<p align="center">
  <b>A fast, private browser for Linux, Windows and Android that syncs to a server you own. The desktop browser is now written in Rust.</b><br>
  Bookmarks, speed dials, history, open tabs, passwords and settings follow you everywhere, on your own server, or optionally your own Google Drive or OneDrive.
</p>

<p align="center">
  <a href="https://github.com/flesheatingbug/mbrowser/actions/workflows/rust-gtk4-appimage.yml"><img alt="Linux (Rust) build" src="https://github.com/flesheatingbug/mbrowser/actions/workflows/rust-gtk4-appimage.yml/badge.svg"></a>
  <a href="https://github.com/flesheatingbug/mbrowser/actions/workflows/rust-win.yml"><img alt="Windows (Rust) build" src="https://github.com/flesheatingbug/mbrowser/actions/workflows/rust-win.yml/badge.svg"></a>
  <a href="https://github.com/flesheatingbug/mbrowser/actions/workflows/android.yml"><img alt="Android build" src="https://github.com/flesheatingbug/mbrowser/actions/workflows/android.yml/badge.svg"></a>
  <a href="https://github.com/flesheatingbug/mbrowser/releases"><img alt="Releases" src="https://img.shields.io/github/v/release/flesheatingbug/mbrowser?include_prereleases&label=release"></a>
</p>

---

## Why mbrowser

- **Your data stays yours.** Sync goes to a small Docker server you host. Nothing is sent to anyone else, and there is no telemetry.
- **Written in Rust, small and fast.** The desktop browser is a Rust program on the web engine your system already has: GTK 4 and WebKitGTK on Linux, Microsoft Edge WebView2 on Windows. No bundled Chromium, a download of a few megabytes, and it updates itself.
- **One browser, three platforms.** Rust for Linux and Windows and a native Android app (Kotlin), all kept in step and syncing the same data.
- **A start page you can arrange.** Visual speed dials with folders, several pages, wallpapers and drag-and-drop, the same on every device.
- **Built-in privacy.** Ad and tracker blocking, an encrypted password vault and private windows are part of the browser, not add-ons.

---

## See it in action

<p align="center">
  <img src="docs/demo/start-page.gif" alt="The start page: speed dial tiles, a folder opening, and the customise panel changing wallpapers" width="85%"><br>
  <sub><b>Start page:</b> speed dials with folders, and a customise panel with wallpapers, tile size and layout. (Rendered from the real start page code with sample tiles.)</sub>
</p>

<p align="center">
  <img src="docs/demo/reader-view.gif" alt="Reader view turning a cluttered article page into clean text, then changing text size and theme" width="85%"><br>
  <sub><b>Reader view:</b> ads, sidebars and cookie banners out, just the article. Text size, font and light/sepia/dark theme. (Rendered from the browser's own reader code on a sample page.)</sub>
</p>

---

## Downloads

| Platform | Download |
|----------|----------|
| 🐧 **Linux** (Rust, AppImage) | [mbrowser-gtk4-x86_64.AppImage](https://github.com/flesheatingbug/mbrowser/releases/download/gtk4-latest/mbrowser-gtk4-x86_64.AppImage) |
| 🪟 **Windows** (Rust, installer) | [mbrowser-rust-windows-x64-setup.exe](https://github.com/flesheatingbug/mbrowser/releases/download/win-rust-latest/mbrowser-rust-windows-x64-setup.exe) · [zip, no install](https://github.com/flesheatingbug/mbrowser/releases/download/win-rust-latest/mbrowser-rust-windows-x64.zip) |
| 🤖 **Android** (APK) | [mbrowser.apk](https://github.com/flesheatingbug/mbrowser/releases/download/latest-apk/mbrowser.apk) |
| 🐳 **Sync server** (Docker) | [Setup guide](#sync-server--docker-setup-dockhand--dockge--portainer--compose) |

> **Linux** needs GTK 4 and WebKitGTK 6 (`sudo pacman -S gtk4 webkitgtk-6.0` on Arch/CachyOS, `sudo apt install libgtk-4-1 libwebkitgtk-6.0-4` on Debian/Ubuntu). **Windows** uses the WebView2 engine built into Windows 10 and 11.
> **Android:** enable *Install from unknown sources* in your device settings, then open the APK to install.
> The older Electron desktop build is still in the [latest-desktop release](https://github.com/flesheatingbug/mbrowser/releases/tag/latest-desktop) but is no longer updated.

----------|----------|
| 🐧 **Linux** (AppImage) | [mbrowser-linux.AppImage](https://github.com/flesheatingbug/mbrowser/releases/download/latest-desktop/mbrowser-linux.AppImage) |
| 🪟 **Windows** (Installer) | [mbrowser-windows-setup.exe](https://github.com/flesheatingbug/mbrowser/releases/download/latest-desktop/mbrowser-windows-setup.exe) |
| 🤖 **Android** (APK) | [mbrowser.apk](https://github.com/flesheatingbug/mbrowser/releases/download/latest-apk/mbrowser.apk) |
| 🐳 **Sync server** (Docker) | [Setup guide](#sync-server--docker-setup-dockhand--dockge--portainer--compose) |

> **Pre-release builds:** the `next` branch publishes newer builds to the `pre-desktop` and `pre-apk` releases.
> **Android:** enable *Install from unknown sources* in your device settings, then open the APK to install.

---

## Features

### Start page and speed dials
- Several **speed dial pages** shown as tabs, with **folders and sub-folders**, kept in the same order on every device
- **Rearrange** by touch-and-hold and drag: tiles move out of the way, hold over a tile to make a folder, drop onto a page tab to move it. On Android the tiles wobble while you rearrange, like a phone home screen
- **Folder pop-up** with search on desktop and a pop-up on Android
- Cards or icon-only look, choose the number of columns, show or hide titles and the add button, background colour or one of **23 wallpapers**
- A compact **add bar** to type an address and add it in one step; deleted tiles go to a recycle bin
- **Add page to…** on Android: add the open page to any speed dial, to a bookmark folder, or to the **home screen**, and keep it in more than one place if you want

### Bookmarks, history and notes
- **Bookmark manager** (`Ctrl+Shift+O`): folder tree, search, sort, drag and drop, multi-select, edit, move and delete, plus a **recycle bin** that keeps items for 30 days
- Import from other browsers and password managers
- Full **history** view with search and a recycle bin
- **Notes** that sync across devices
- A **side panel** for bookmarks, history, downloads, notes and your own web panels

### Passwords
- **Encrypted vault** (AES-256-GCM): protect it with a master password that works on every device, or with a device key that keeps it on one computer
- **Logins, cards and addresses** with autofill; logins have names and folders
- A key icon in the address bar fills saved logins, on desktop and Android
- Imports from Bitwarden, Chrome and Vivaldi, LastPass, 1Password and KeePass

### Privacy and security
- **Ad and tracker blocker** using EasyList, EasyPrivacy and uBlock filter lists, with element hiding and a per-site allow list
- **Private windows and tabs** with separate storage, Do Not Track and Global Privacy Control
- Certificate details in the address bar, and a warning page for invalid certificates
- No telemetry

### Browsing
- **Search engine badge** in the address bar: click it to switch the engine for this search
- **Translate** a page or selected text, **find in page**, zoom, and a status bar with tab count and time
- **Desktop site** mode remembered per site, and a browser identity setting for sites that are picky about browsers
- Downloads manager with a right-click menu: open, show in folder, copy address, restart, pause and remove
- **Tabs from other devices**, kept in sync
- Tab bar on top or on the left, a customisable toolbar and customisable keyboard shortcuts
- **Quick commands** (`F2`) to find any action by name

### Look and feel
- **14 themes** (including Midnight, Nord, Dracula, Solarized and a high-contrast one) and custom themes, or follow the system
- Several app icons to choose from, slim themed scrollbars and a rounded, framed page area
- First-run **setup wizard** to connect to a server or start standalone, pick a theme and search engine, and choose how the vault is protected

### Home network mode
- Type `192.168.1.1`, `router.lan` or `nas:8080` and it opens **your home network's** router or NAS, from anywhere, on desktop and Android. Everything else browses normally from where you are.
- It works through your own sync server: the browser opens an authenticated tunnel to the server, which connects to the device. Nothing goes through anyone else's service.
- It has its own **Home network** page in settings: you sign in with your server account (password, and the one-time code if you use one), and the sign-in is remembered per profile with a Sign out button. Each profile has its own switch and servers, and you can save several servers and pick which one to use.
- Switch it on in the status bar (desktop), the menu or Settings (Android). It needs `ALLOW_TUNNEL=true` on the server; see the security notes in [Sync server setup](#environment-variables).

### Sync with Google Drive or OneDrive
- No server needed: pick **Google Drive** or **OneDrive** under Settings > Sync (desktop and Android). It is a per-profile choice and your own server stays available.
- Everything is **encrypted on your device** (AES-256-GCM, key from a sync passphrase you choose) before it is uploaded to the app's private folder in your drive. The passphrase never leaves your devices; if you forget it, the synced data cannot be recovered.
- First device: sign in, then make up a passphrase. Other devices: sign in and enter the same passphrase.
- On Android, drive **profiles** are listed in the menu (tap the profile row) and you can add new ones. Data that belongs to another account or profile is never uploaded into the drive.
- Sign-in opens inside the browser itself. Sign-in uses only access to the app's own hidden folder, not the rest of your drive.

### Extensions (beta, older Electron build only)
- Install unpacked Chrome extensions (MV2 or MV3) or paste a **Chrome Web Store link** to download and install directly
- Content-script-only extensions work: they inject into pages, `chrome.storage` is available, and the toolbar button and popup open normally
- **Permanent beta limitation:** Electron does not run MV3 background service workers. Extensions that rely on one — AdBlock, uBlock Origin, most large MV3 ad blockers — will install and their content scripts may inject, but the popup and options page will be blank because they cannot reach the background. Extensions with no service worker (OFMB, Stylus, most simple MV2 extensions) work as expected. Extensions apply to normal tabs only, not private windows. This limitation is in Electron itself and is unlikely to change.

### Profiles
- Separate **profiles**, each in its own window with its own data, avatar and settings
- Choose a default profile, reopen the last one on launch, or reset a profile or the whole app

### Android
- A native app, not a wrapper: address bar with **voice and QR search**, tabs, a bottom toolbar and a full menu
- **Hides the address bar and toolbar** as you scroll down fast, and brings them back when you scroll up (can be turned off in settings)
- **Long-press** links and images for a menu: open in a new or private tab, copy, share and image options
- Speed dials fill the width when you rotate the phone
- Pull to refresh, find in page, translation, desktop site and passwords all built in

### Sync server
- A small, dependency-free **Python and SQLite** server that runs in Docker, with a **web interface**
- Accounts and API keys, with keys that can be shown and copied
- Syncs **bookmarks, history, open tabs, notes, settings, speed dial layout and the encrypted vault**, with conflict handling so two devices never overwrite each other silently
- Backup and restore of your data

---

## How it works

```
  Linux   (Rust · GTK 4 + WebKitGTK)  ──┐
  Windows (Rust · WebView2)           ──┼──  HTTPS  ──▶  your sync server (Docker, SQLite)
  Android (native Kotlin)             ──┘
```

The two desktop builds are Rust programs that share their sync, password vault and home-network code and use the same
internal pages (start page, settings, bookmarks, history, passwords). The Linux build draws a native GTK 4 toolbar and
tab strip; the Windows build draws its own title bar and runs on the WebView2 engine that ships with Windows.

Everything is encrypted in transit, and the password vault is encrypted on your device before it is sent, so the server only ever stores ciphertext for it.

---

## Screenshots

### Desktop — first run

The setup wizard opens the first time you start mbrowser. Connect to your sync server or start standalone, pick a theme and search engine, and choose how the password vault is protected.

| Welcome | Sync server |
|---|---|
| ![Welcome](docs/screenshots/desktop-setup-1-welcome.png) | ![Sync server](docs/screenshots/desktop-setup-2-sync.png) |

| Theme and search engine | Profile and password vault |
|---|---|
| ![Theme](docs/screenshots/desktop-setup-3-theme.png) | ![Profile](docs/screenshots/desktop-setup-4-profile.png) |

### Desktop — default start page

![Desktop start page](docs/screenshots/desktop-start-page.png)

### Android

The native Android app: a speed dial start page with your wallpaper, a full menu, and the same themes and sync as the desktop browser.

<p align="center">
<img src="docs/screenshots/android-start-page.png" width="280" alt="Start page" title="Start page">
<img src="docs/screenshots/android-menu.png" width="280" alt="Menu" title="Menu">
<img src="docs/screenshots/android-toolbar.png" width="280" alt="Bottom toolbar" title="Bottom toolbar">
<img src="docs/screenshots/android-appearance.png" width="280" alt="Appearance" title="Appearance">
<img src="docs/screenshots/android-start-page-settings.png" width="280" alt="Start page settings" title="Start page settings">
<img src="docs/screenshots/android-settings.png" width="280" alt="Settings" title="Settings">
<img src="docs/screenshots/android-privacy.png" width="280" alt="Privacy and security" title="Privacy and security">
<img src="docs/screenshots/android-sync.png" width="280" alt="Sync" title="Sync">
</p>

<p align="center">
<img src="docs/screenshots/android-appearance-light.png" width="280" alt="Appearance (light theme)" title="Appearance (light theme)">
<img src="docs/screenshots/android-settings-light.png" width="280" alt="Settings (light theme)" title="Settings (light theme)">
</p>

<sub>In order: Start page, Menu, Bottom toolbar, Appearance, Start page settings, Settings, Privacy and security, Sync. Then the light theme: Appearance and Settings.</sub>

---

## Installing on Linux

```bash
chmod +x mbrowser-gtk4-x86_64.AppImage
./mbrowser-gtk4-x86_64.AppImage
```

The first start adds mbrowser to your application menu. It checks for updates by itself (Menu > Check for updates).

### From source

Needs Rust, GTK 4 and WebKitGTK 6 development files.

```bash
git clone https://github.com/flesheatingbug/mbrowser.git
cd mbrowser/rust-gtk4
cargo build --release
MBROWSER_ASSETS=.. ./target/release/mbrowser-gtk4
```

---

## Installing on Windows

Run **mbrowser-rust-windows-x64-setup.exe**. No administrator rights are needed: it installs for your user, adds a
Start menu entry and registers mbrowser so you can pick it as the default browser in Settings > Apps > Default apps.
Or unzip **mbrowser-rust-windows-x64.zip** anywhere and run `mbrowser.exe`. Both update themselves.

If you see a Windows Defender SmartScreen warning, click **More info → Run anyway**. The app is not code-signed.
Your data is kept in `%APPDATA%\mbrowser-rs`.

---

## Keyboard shortcuts

| Action | Shortcut |
|--------|----------|
| Settings | `Ctrl+,` |
| Quick commands | `F2` |
| Side panel | `F4` |
| History | `Ctrl+H` |
| Bookmarks | `Ctrl+Shift+O` |
| Password manager | — (use Quick Commands) |
| New tab | `Ctrl+T` |
| New private window | `Ctrl+Shift+P` |
| Find in page | `Ctrl+F` |

---

## Sync server — Docker setup (Dockhand / Dockge / Portainer / Compose)

mbrowser can run completely standalone (no server needed), or you can self-host the sync server to sync across devices.

### Quick start with a stack manager (Dockhand, Dockge, Portainer)

1. Create a new stack in your manager and paste the contents of [`server/stack.yaml`](server/stack.yaml).
2. Edit the volume path to wherever you want to store data, e.g.:
   ```yaml
   - /opt/mbrowser-sync/data:/config
   ```
3. Set `PUID`/`PGID` to match your server user (run `id` to check).
4. Deploy the stack.

### Quick start with Docker Compose

```bash
# 1. Clone the repo (or just download the server/ folder)
git clone https://github.com/flesheatingbug/mbrowser.git
cd mbrowser/server

# 2. Copy and edit the env file
cp .env.example .env
nano .env   # set CONFIG_PATH, PUID, PGID, TZ

# 3. Build and start
docker compose up -d --build

# 4. Watch the log
docker compose logs -f
```

The web interface and API will be available at **http://your-server:4242**.

### Environment variables

| Variable | Default | Description |
|----------|---------|-------------|
| `CONFIG_PATH` | `./config` | Host path where the database is stored |
| `HTTP_PORT` | `4242` | Port exposed on the host |
| `PUID` / `PGID` | `1000` | File ownership (run `id` on the host) |
| `TZ` | `Etc/UTC` | Timezone (e.g. `Europe/London`) |
| `ADMIN_USER` | *(blank)* | Auto-create first admin on first run |
| `ADMIN_PASSWORD` | *(blank)* | Auto-create first admin on first run |
| `TRUST_PROXY` | `true` | Trust `X-Forwarded-For` from a reverse proxy |
| `SESSION_DAYS` | `7` | Web login session lifetime |
| `ALLOW_TUNNEL` | `false` | Lets Home network mode (desktop and Android) reach private LAN addresses through the server (needs Websockets support on Nginx Proxy Manager) |
| `TUNNEL_KEY_AUTH` | `false` | Home network normally needs the account password (and one-time code). `true` also lets a plain sync key open the tunnel |
| `TUNNEL_ALLOW` | _(empty)_ | Limit the tunnel to these networks, e.g. `192.168.1.0/24,192.168.2.10`. Empty = any private address. Recommended |

### Home network mode: security
It is off unless you set `ALLOW_TUNNEL=true`. What protects it, and what to know:
- Every tunnel needs a Home network sign-in: your account password plus the one-time code if the account has one (a sync key alone is refused unless you set `TUNNEL_KEY_AUTH=true`). The sign-in gives a token that opens the tunnel only, not your synced data, and Sign out revokes it. Tunnels only reaches **private** addresses (192.168.x.x, 10.x.x.x, 172.16-31.x.x, fc00::/7). Never public addresses, localhost or link-local, so it cannot be used as an open proxy to the internet.
- Whoever can sign in to the account can reach your LAN through the server while the tunnel is on, so use a strong password and the one-time code. Remove a lost device's "Home network" key from the server's web page.
- Set `TUNNEL_ALLOW` to the networks you actually want (for example your router and NAS). Without it, "private" also includes other containers on the server's Docker networks.
- Use HTTPS to your server so the browser-to-server leg is encrypted. The server-to-device leg is whatever the device speaks (usually plain http on your LAN).
- While the mode is on, the small local proxy listens on `127.0.0.1`, so other programs on the same computer or phone could use it too. It adds no way into your LAN beyond what your sync key already allows, but it is why the mode is off by default.

### Behind Nginx Proxy Manager

1. In the stack / compose file, **remove** the `ports:` block and uncomment the `networks:` section — set it to your NPM Docker network name.
2. In NPM, create a **Proxy Host** pointing to `mbrowser-sync:4242`.
3. Enable **Websockets support** and add an SSL certificate.

> **Note**: Do not add an Access List to the proxy host — it returns its own 401 which breaks the browser's sync login.

### Connecting the browser

1. Open **Settings → Sync**.
2. Enter your server address (e.g. `https://sync.example.com` or `http://192.168.1.50:4242`).
3. Click **Sign in** and enter your server account credentials.
4. The browser will start syncing automatically.

The server admin panel is available from **Settings → Server Admin** directly inside the browser.

### Maintenance commands

```bash
# List all users
docker exec mbrowser-sync python -m app.cli list-users

# Reset a user's password
docker exec mbrowser-sync python -m app.cli reset-password <username>

# View sync stats
docker exec mbrowser-sync python -m app.cli stats
```

---

## Image update (Docker)

The server image is rebuilt automatically whenever `server/` changes on the `main` branch and published to the GitHub Container Registry:

```
ghcr.io/flesheatingbug/mbrowser-sync:latest
```

To update a running container: pull the new image and redeploy the stack in your manager, or:

```bash
docker compose pull && docker compose up -d
```

---

## Building from source

GitHub Actions builds the Linux AppImage (`rust-gtk4-appimage.yml`), the Windows installer and zip (`rust-win.yml`)
and the Android APK. To build the desktop browser yourself:

```bash
cd rust-gtk4 && cargo build --release   # Linux (needs GTK 4 + WebKitGTK 6 dev files)
cd rust-win  && cargo build --release   # Windows (WebView2)
```

Run the result with `MBROWSER_ASSETS` pointing at the repository folder, which holds the internal pages.

---

## Project structure

```
mbrowser/
├── rust-gtk4/           # Linux browser in Rust: GTK 4 window, native toolbar and tabs, WebKitGTK
├── rust-win/            # Windows browser in Rust: tao + wry on WebView2, installer in rust-win/installer
├── pages/               # Internal browser pages (my://), shared by every desktop build
│   ├── start.html       # Speed dial / new tab page
│   ├── settings.html    # Settings
│   ├── bookmarks.html, history.html, passwords.html, downloads.html, profiles.html, ...
├── ui.html, overlay.html, page-preload.js   # Toolbar, pop-ups and page bridge (used by the Windows build)
├── assets/              # Icons, wallpapers, themes, reader view and cookie-banner scripts
├── server/              # Self-hosted sync server (Python, SQLite, Docker)
├── android/             # Android app (Kotlin)
└── main.js, lib/        # The older Electron desktop build (no longer updated)
```

---

## License

MIT
