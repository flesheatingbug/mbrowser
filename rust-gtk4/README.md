# mbrowser-gtk4

mbrowser on GTK 4 + WebKitGTK 6. The tab strip, toolbar, address bar (with suggestions), find bar, bookmark popup and
menus are native GTK widgets; the internal pages (my://settings, my://bookmarks, my://history ...) are the same HTML
files the Electron version uses. It sits beside the older GTK 3 port in `rust/` until it catches up.

## Run (CachyOS / Arch)
```
sudo pacman -S webkitgtk-6.0 gtk4
chmod +x mbrowser-gtk4-x86_64.AppImage
./mbrowser-gtk4-x86_64.AppImage
```
The AppImage uses the system WebKitGTK 6 and GTK 4. Download it from the latest "Rust GTK4 AppImage" Actions run.
To build locally: `cargo run --release` in this folder (needs `webkitgtk-6.0` and `gtk4`), with `MBROWSER_ASSETS`
pointing at the repo root if you run the binary from somewhere else.

Data lives in `~/.config/mbrowser-rs` (same files as the GTK 3 port, so bookmarks, history and settings carry over);
other profiles in `~/.config/mbrowser-rs/profiles/<id>`, started with `--profile=<id>`.

## Look
Theme "System" (the default) follows your GTK theme. Any other mbrowser theme colours the tab strip and toolbar too.

## Shortcuts
Ctrl+T / Ctrl+Shift+T / Ctrl+Shift+N new, reopen closed, private tab · Ctrl+W close · Ctrl+Tab, Ctrl+PgUp/PgDn, Ctrl+1–9
switch · Ctrl+L / F6 address bar · Ctrl+F find (Enter / Shift+Enter, Ctrl+G) · Ctrl+D bookmark · Ctrl+H history ·
Ctrl+J downloads · Ctrl+Shift+O bookmarks · Ctrl+R / F5 reload (Shift = skip cache) · Ctrl+Alt+R reader view ·
Ctrl+P print · Ctrl +/−/0 zoom · F11 full screen · F12 developer tools · Alt+Left/Right back/forward · Alt+Home home ·
Ctrl+Q quit. In the address bar, Shift+Delete removes a highlighted history suggestion.
