# mbrowser on Windows

The Windows version is written in Rust (`rust-win/`) and runs on Microsoft Edge WebView2, the web engine built into
Windows 10 and 11. It uses the same start page, settings, bookmarks, history and password pages as the Linux version.

## Install
- Download **mbrowser-rust-windows-x64-setup.exe** from the
  [win-rust-latest release](https://github.com/flesheatingbug/mbrowser/releases/tag/win-rust-latest) and run it.
  It installs for your user (no administrator rights), adds a Start menu entry and lets you choose mbrowser as the
  default browser in Settings > Apps > Default apps.
- Or take **mbrowser-rust-windows-x64.zip**, unzip it anywhere and run `mbrowser.exe`.
- Either way it updates itself (Settings > About > Check for updates).
- Windows shows a SmartScreen warning because the program is not code-signed: choose "More info", then "Run anyway".

## Your data
- Kept in `%APPDATA%\mbrowser-rs`, one folder per profile.
- To use the same bookmarks, history, tabs and passwords as your other devices: Settings > Sync, enter your server
  address and sign in. Unlock the password vault with the same master password.

## Title bar
mbrowser draws its own title bar: drag the window by the empty part of the tab strip. Settings > Appearance >
"Use the system title bar" brings back the Windows one (after a restart).

## Build it yourself
Install Rust (https://rustup.rs) and run `cargo build --release` in `rust-win/`, then start
`target\release\mbrowser-win.exe` with `MBROWSER_ASSETS` set to the repository folder. The GitHub workflow
`.github/workflows/rust-win.yml` builds the zip and the installer (Inno Setup, `rust-win/installer/mbrowser.iss`).

The older Electron version (`main.js`, `build-windows.cmd`) is still in the repository but no longer updated.
