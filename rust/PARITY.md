# mbrowser desktop (Electron 0.9.x) — feature checklist for the Rust port

Tick a box when the Rust build does it **and you have tried it**.
`[rust]` = CLAUDE.md says the Rust build already has it (untested on hardware unless you ticked it).
`[not yet]` = CLAUDE.md says it is missing from the Rust build. Everything else: unknown, check it.

## 1. Window, tabs and navigation
- [ ] Multiple windows; new window, new private window (private session, no history) [rust: windows partly]
- [ ] Tab strip: new tab, close, reorder by drag, next/previous tab, middle-click close
- [ ] Tab position / focus options for new tabs (`tabs.newTabPosition`, `newTabFocus`)
- [ ] Tab context menu: Duplicate, Pin/Unpin, Mute/Unmute, Close Other Tabs, Rename Tab…, Reset Tab Name, Move to New Window, Move to Window, Reopen Closed Tab
- [ ] Rename tab (Escape/click away cancels) [rust]
- [ ] Pinned tabs
- [ ] Tab audio indicator and mute
- [ ] Tab stacks: drop a tab on another (0.7 s dwell), Unstack Tabs, saved in session [rust]
- [ ] Split view: N columns, draggable dividers, drop-zone overlay when dragging a tab, Ctrl+Alt+S, Remove from Split View, Close Split View [not yet]
- [ ] Mouse wheel over the tab strip scrolls tabs; click active tab scrolls page to top
- [ ] Lazy loading of background tabs; pause background video
- [ ] All Tabs / Recently closed list (sections fold away), shows tabs from other synced devices, remembered after restart
- [ ] Session restore: every window and tab, stack groups, restores on start
- [ ] Back/Forward/Reload/Stop; reload button turns into Stop while loading
- [ ] Reload (Ignore Cache)
- [ ] Back in a link-opened tab closes it and returns to the opener
- [ ] Loading bar under background tabs that load
- [ ] Opt-in mouse gestures (`pages.mouseGestures`)
- [ ] Toggle Fullscreen (page and video)
- [ ] Find in Page (with result count)
- [ ] Zoom in / out / reset, per-site zoom, default zoom
- [ ] Print preview and print with system dialog
- [ ] Capture page screenshot
- [ ] View page source, Developer Tools
- [ ] Popups: sign-in / payment popups with working opener (Google, Microsoft, PayPal, Stripe…)
- [ ] Open external-scheme links (asks, then `shell.openExternal`)

## 2. Address bar and search
- [ ] Combined address / search box, Paste and Go, Focus Address Bar
- [ ] Suggestions (history, bookmarks, search); × removes a history entry
- [ ] Search engines list, default engine, manage engines, engine badge (applies to next search only unless "remember switched")
- [ ] Site-info button (connection / certificate info), "Not secure" label
- [ ] Certificate error page with per-host exception
- [ ] Private-window badge
- [ ] Drag the site icon to the desktop to make a shortcut (`.desktop` / `.url`)
- [ ] Right-click a plain-text web address: Go to / Open in new tab
- [ ] Quick Commands palette (command search)
- [ ] Bookmark star (Bookmark / Unbookmark Page), Add Page to Speed Dial
- [ ] Reader View button on article pages
- [ ] Translate Page (banner) [open item: not on desktop yet]
- [ ] Extension toolbar buttons (beta) [not yet]

## 3. Start page (speed dial)
- [ ] Speed dial tiles with thumbnails, folders and multiple pages (groups) [rust]
- [ ] Add / edit / remove / reorder tiles; Add button
- [ ] Layout options: tile size, columns, gap, margins, titles, brand, search box, dial style
- [ ] Long tile names scroll on hover
- [ ] Wallpaper (built-in set + custom), background colour
- [ ] Dashboard section (`showDashboard`)
- [ ] Starter tiles only on a local profile, not when joining a server with existing dials
- [ ] Welcome / setup wizard on first run (also "re-run", "new profile wizard")

## 4. Bookmarks, history, notes, downloads
- [ ] Bookmark manager with folders, search, edit, delete [rust]
- [ ] Recycle bin for bookmarks [rust]
- [ ] Bookmarks bar ("Bookmarks bar" folder, show/hide) [not yet]
- [ ] History page with search, delete entries, recycle bin, clear [rust]
- [ ] History deletion tombstones (removals sync, no resurrection) [rust: not yet]
- [ ] Notes page and panel [rust]
- [ ] Downloads: list, progress, pause / resume / restart, open file, Show in folder (default file manager), copy address, remove, remove all finished
- [ ] Download directory / ask where to save
- [ ] Downloads menu in the toolbar
- [ ] Library page (Synced Tabs & Library)
- [ ] Import bookmarks, history and passwords from other browsers / files [not yet]

## 5. Side panel
- [ ] Side panel open/close, resizable, left or right
- [ ] Panels: Bookmarks, History, Downloads, Notes
- [ ] Web panels (user-added sites)

## 6. Passwords and autofill
- [ ] Encrypted vault (AES-256-GCM, scrypt), tombstones, merge by `updated` [not yet]
- [ ] Vault modes: master password / device key; switching re-encrypts [not yet]
- [ ] "Only type it once" remembered key; auto-lock minutes [not yet]
- [ ] Join an existing server vault, never create a rival [not yet]
- [ ] Login form detection, save / update prompt, "Never for this site", dismiss [not yet]
- [ ] Autofill dropdown on login forms, unlock prompt when vault is locked [not yet]
- [ ] Vault in private windows (`passwords.inPrivate`) [not yet]
- [ ] Cards and addresses autofill [not yet]
- [ ] Password manager page: list, search, edit, delete, recycle bin, export [not yet]
- [ ] Passkey setting [not yet]
- [ ] Pairing via QR code (`pair:qr`)

## 7. Privacy and security
- [ ] Tracker / ad blocker with filter lists (Electron: content filtering; Rust: script-based) [rust: script version]
- [ ] Per-site blocker toggle ("Block Trackers on This Site"), shield button, allow-host list
- [ ] Custom blocklist
- [ ] Cookie pop-up hider (reject click budget, backdrop cleanup)
- [ ] Do Not Track
- [ ] Force dark mode (global + per site) [not yet]
- [ ] Clear data on exit
- [ ] Private windows: separate session
- [ ] Lock profile (Ctrl+Shift+L): cover all windows, pause/mute media, block shortcuts, optional password [not yet]
- [ ] Profile password gate on startup
- [ ] Certificate exceptions list

## 8. Identity and compatibility
- [ ] Chrome-like user agent and UA client hints
- [ ] "Identify This Page As" Chrome / Firefox / Safari, remembered per site (menu + context menu)
- [ ] Firefox identity list for sites that block Chrome (elevenforum.com …) in Settings
- [ ] Browser-ID setting (General)
- [ ] Auth-popup mode (no preload / debugger on Google, Microsoft, GitHub… popups)
- [ ] Payment popups (PayPal, Shop Pay, Stripe, Google Pay)

## 9. Reader view
- [ ] Article detection, address-bar button, Ctrl+Alt+R [rust]
- [ ] Overlay with text size, font, theme controls [rust]

## 10. Context menus
- [ ] Page menu: Back, Forward, Reload, Print, Translate, View source, Inspect
- [ ] Link menu: open in new tab / background tab / window / private, copy, save link
- [ ] Image menu: open, save, copy image / address, Open Image in…
- [ ] Media menu: Loop, Show Controls, Pause, Save, Picture-in-Picture
- [ ] Text menu: Cut / Copy / Paste / Select All, search selection, spell-check suggestions
- [ ] Extension context entries [not yet]

## 11. Appearance and settings
- [ ] Themes (built-in + custom), accent override, `my://assets/theme.css` variables [rust]
- [ ] Tab bar position, status bar, native title bar option, app icon choice
- [ ] Toolbar customisation (which buttons show)
- [ ] Settings page with all groups: General, Appearance, Tabs, Search, Privacy, Passwords, Downloads, Panel, Pages, Keyboard, Sync, Profiles [rust: settings groups]
- [ ] Keyboard shortcut overrides
- [ ] Beta features switch (per computer, never synced)
- [ ] Startup behaviour (restore / homepage / start page), homepage, new tab page
- [ ] Settings reset-all
- [ ] About page with version and "What's new" changelog
- [ ] Auto-update check / install, update banner
- [ ] Ask / set as default browser (Linux MIME + KDE/gio, Windows flow)

## 12. Profiles
- [ ] Separate instances per profile (`--profile=<id>`, single-instance lock each) [rust]
- [ ] Profile picker / manager page, avatars, colours, default profile, open-last
- [ ] Add profile: local, new on server, existing on server (asks account password), new server
- [ ] Profile switch from the menu; Quit this profile
- [ ] Per-profile settings, lock, home-network and cloud settings

## 13. Sync
- [ ] Self-hosted server: login (account + TOTP / recovery code) or API key [rust: sync]
- [ ] Bookmarks (rev counters), history (rev + tombstones), open tabs, settings (base + 409), vault [rust: all but vault]
- [ ] Auto sync every 5 minutes, "Sync Now", sync status [rust]
- [ ] Device name, per-device tabs list
- [ ] Settings sync with per-device exclusions (beta, lock, etc. never synced)
- [ ] Google Drive / OneDrive backend with encrypted files, OAuth PKCE on loopback [not yet]
- [ ] Server Admin page (users, profiles, backup / restore)

## 14. Home network mode
- [ ] Tunnel client over `/api/tunnel`, local HTTP proxy, PAC for LAN ranges and `.lan` / `.local` [not yet]
- [ ] Status-bar chip toggle, per-profile servers and tokens, tunnel-only sign-in [not yet]

## 15. Extensions (beta)
- [ ] Load unpacked Chrome extension; install from Chrome Web Store link (CRX unpack) [not yet]
- [ ] Extension list / enable / remove / options page
- [ ] Toolbar buttons with popup, right-click Options / Hide / Manage [not yet]

## 16. System integration
- [ ] Wayland-first (CachyOS / KDE), X11 fallback
- [ ] `.desktop` launcher refresh after AppImage updates; icon in task manager
- [ ] Open links from other apps into a running instance
- [ ] Windows: installer, default-browser flow
- [ ] Media keys
- [ ] Single-instance lock per profile
