#!/usr/bin/env python3
"""Release notes for the mbrowser releases: a download table (Rust builds first) and a changelog.

The changelog lists the last builds of one workflow, each with the commits since the previous
successful build of that workflow, limited to the paths that go into that platform's build.

  python3 .github/scripts/release_notes.py linux   [--build N --sha SHA] [--builds 15]
  python3 .github/scripts/release_notes.py windows ...
  python3 .github/scripts/release_notes.py android ... [--archived]   (one build only, for apk-build-N)
  python3 .github/scripts/release_notes.py electron                    (old Electron release, no longer updated)

--build/--sha add the build that is running now (not yet "success" in the API); without them the
newest successful build is described (used by release-notes.yml to refresh published releases).
Needs gh (GH_TOKEN) and a full git history (actions/checkout with fetch-depth: 0).
"""
import argparse
import datetime
import json
import os
import subprocess
import sys

REPO = os.environ.get("GITHUB_REPOSITORY", "flesheatingbug/mbrowser")
DL = f"https://github.com/{REPO}/releases/download"
TAG = f"https://github.com/{REPO}/releases/tag"

PLATFORMS = {
    "linux": {
        "workflow": "rust-gtk4-appimage.yml",
        "paths": ["rust-gtk4", "page-preload.js", "pages", "assets/reader.js", "assets/cookiehide.js"],
        "about": "**mbrowser Rust for Linux** (GTK 4 + WebKitGTK). Download `mbrowser-gtk4-x86_64.AppImage`, "
                 "make it executable and run it. Needs webkitgtk-6.0 and gtk4 (Arch/CachyOS: "
                 "`sudo pacman -S webkitgtk-6.0 gtk4`). The browser updates itself from this release.",
    },
    "windows": {
        "workflow": "rust-win.yml",
        "paths": ["rust-win", "ui.html", "overlay.html", "resizer.html", "gate.html", "lock.html",
                  "preload.js", "page-preload.js", "pages", "assets",
                  ":(exclude)assets/changelog.json"],  # the Electron/Android "What's new" list
        "about": "**mbrowser Rust for Windows** (WebView2). Install with `mbrowser-rust-windows-x64-setup.exe` "
                 "(no admin needed; installs for your user, adds a Start menu entry and default-browser "
                 "registration), or unzip `mbrowser-rust-windows-x64.zip` anywhere and run mbrowser.exe. "
                 "Needs the WebView2 runtime (built into Windows 10/11). Updates itself either way.",
    },
    "android": {
        "workflow": "android.yml",
        "paths": ["android"],
        "about": "**mbrowser for Android.** Install `mbrowser.apk` on your phone. The app updates itself from this release.",
    },
}


def downloads_table():
    return "\n".join([
        "## Download mbrowser",
        "",
        "| Platform | Download |",
        "|----------|----------|",
        f"| 🐧 **Linux** (Rust, AppImage) | [mbrowser-gtk4-x86_64.AppImage]({DL}/gtk4-latest/mbrowser-gtk4-x86_64.AppImage) |",
        f"| 🪟 **Windows** (Rust, installer) | [mbrowser-rust-windows-x64-setup.exe]({DL}/win-rust-latest/mbrowser-rust-windows-x64-setup.exe) · "
        f"[zip, no install]({DL}/win-rust-latest/mbrowser-rust-windows-x64.zip) |",
        f"| 🤖 **Android** (APK) | [mbrowser.apk]({DL}/latest-apk/mbrowser.apk) |",
        "",
        f"Release pages: [Linux]({TAG}/gtk4-latest) · [Windows]({TAG}/win-rust-latest) · [Android]({TAG}/latest-apk). "
        f"The old Electron build ([latest-desktop]({TAG}/latest-desktop)) is no longer updated.",
    ])


def gh_json(path):
    out = subprocess.run(["gh", "api", path], check=True, capture_output=True, text=True).stdout
    return json.loads(out)


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, text=True).stdout.strip()


def has_commit(sha):
    return subprocess.run(["git", "cat-file", "-e", sha + "^{commit}"], capture_output=True).returncode == 0


def runs(workflow, limit):
    """Successful master builds of a workflow, newest first: [(run_number, sha, date)]."""
    found = []
    for page in range(1, 4):
        data = gh_json(f"repos/{REPO}/actions/workflows/{workflow}/runs"
                       f"?branch=master&status=success&per_page=100&page={page}")
        for r in data.get("workflow_runs", []):
            if r.get("event") in ("push", "workflow_dispatch"):
                found.append((r["run_number"], r["head_sha"], r["created_at"][:10]))
        if len(data.get("workflow_runs", [])) < 100 or len(found) > limit + 1:
            break
    return found


def commits(prev, cur, paths):
    rng = f"{prev}..{cur}" if prev and has_commit(prev) else None
    args = ["log", "--no-merges", "--pretty=format:- %s (%h)"]
    args += [rng] if rng else ["-n", "10", cur]
    return git(*args, "--", *paths)


def changelog(platform, build, sha, limit):
    p = PLATFORMS[platform]
    rs = runs(p["workflow"], limit + 1)
    if build and sha and all(n != build for n, _, _ in rs):
        rs.insert(0, (build, sha, datetime.date.today().isoformat()))
    rs.sort(key=lambda r: -r[0])
    # several runs of the same commit (re-runs, manual runs): keep the first build of each commit
    seen, uniq = set(), []
    for r in sorted(rs, key=lambda r: r[0]):
        if r[1] not in seen:
            seen.add(r[1])
            uniq.append(r)
    rs = sorted(uniq, key=lambda r: -r[0])
    parts = []
    for i, (n, s, day) in enumerate(rs[:limit]):
        prev = rs[i + 1][1] if i + 1 < len(rs) else None
        body = commits(prev, s, p["paths"]) or "- No code changes for this platform (rebuild)."
        parts.append(f"### Build {n} · {day} · `{s[:7]}`\n{body}")
    return "\n\n".join(parts)


def main():
    sys.stdout.reconfigure(encoding="utf-8")  # Windows runners default to cp1252 (emoji in the table)
    ap = argparse.ArgumentParser()
    ap.add_argument("platform", choices=[*PLATFORMS, "electron"])
    ap.add_argument("--build", type=int)
    ap.add_argument("--sha")
    ap.add_argument("--builds", type=int, default=15)
    ap.add_argument("--archived", action="store_true", help="one build only (numbered Android releases)")
    a = ap.parse_args()

    if a.platform == "electron":
        print("> [!WARNING]\n> **The Electron build is no longer updated** (since December 2026). "
              "Use the Rust builds for Linux and Windows, or the Android app, listed below.\n\n"
              + downloads_table()
              + "\n\n## Old Electron files\n\n"
              + f"| 🐧 Linux | [mbrowser-linux.AppImage]({DL}/latest-desktop/mbrowser-linux.AppImage) |\n"
              + "|----------|------|\n"
              + f"| 🪟 Windows | [mbrowser-windows-setup.exe]({DL}/latest-desktop/mbrowser-windows-setup.exe) |\n")
        return

    p = PLATFORMS[a.platform]
    if not a.build:  # refresh of a published release: describe the newest successful build
        newest = runs(p["workflow"], 1)
        if newest:
            a.build, a.sha = newest[0][0], newest[0][1]
    sha = a.sha or git("rev-parse", "HEAD")
    head = p["about"]
    if a.build:
        head += f"\n\nThis release: build **{a.build}**, commit `{sha[:7]}`."
    if a.archived:
        log = changelog(a.platform, a.build, sha, 1)
        print(f"Archived build {a.build}, commit `{sha[:7]}`. The newest build is in [latest-apk]({TAG}/latest-apk).\n\n"
              f"## Changes in this build\n\n{log}")
        return
    log = changelog(a.platform, a.build, sha, a.builds)
    print(f"{head}\n\n{downloads_table()}\n\n## Changelog\n\n{log}")


if __name__ == "__main__":
    sys.exit(main())
