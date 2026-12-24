# Manifold

A Windows terminal for running several coding agents at once, based on [cmux](https://github.com/manaflow-ai/cmux). cmux itself is macOS-only (Swift, AppKit, libghostty). This is a new implementation in Rust, Tauri 2, xterm.js and WebView2, written from cmux's source and docs. It is an unofficial personal port. The settings file, data folder and pipe keep the name cmux.

## Run

Open **Manifold** from the Start menu. `scripts/package.sh` installs the built programs to `%LOCALAPPDATA%\Programs\Manifold` and makes that entry. To uninstall, delete the folder and the entry.

`mfld.exe` has to sit next to `Manifold.exe`. Every terminal inside the app gets the command `mfld` on its PATH; `manifold` and the old name `cmux` do the same.

## What works

- **Workspaces** in a sidebar with the git branch, changed-files mark, pull request (through `gh`), folder, listening ports, latest notification, status lines and progress. Drag to reorder; right-click for color, pin and rename.
- **Panes and tabs.** Split, resize, zoom, drag tabs between panes, onto edges or onto a workspace. Panes even out whenever one opens or closes (`panes.autoResize`); sizes you set by hand last until then. Shells nobody used and commands that finished minimize to buttons in the title bar after a while (`panes.minimizeEmptyAfter`, `minimizeFinishedAfter`); nothing is closed, and a pane comes back when you click it or something runs in it.
- **Agent notifications.** Blue ring on the pane, dot on the tab, badge in the sidebar, a notification list and a Windows toast. Sources: Claude Code hooks, `mfld notify`, and OSC 9, 99 and 777.
- **Claude Code** needs no setup. Inside the app `claude` runs through a small shim that adds hooks for that launch only (`--settings`). `~/.claude/settings.json` is never edited.
- **Claude can open panes.** Interactive sessions are told when a pane helps (servers, long runs, pages) and when it is clutter, and each message carries the list of open panes (`automation.claudeOpensPanes`). Claude's normal permission prompts still apply.
- **Subagents at a glance.** While Claude runs subagents, a strip above the chat has one line for each: name, what it is doing now, time. Click a line for its task, latest steps and result. Finished rounds fold to one line and go with your next message (`automation.showSubagents`).
- **Claude sessions in the sidebar.** Every session that ran in Manifold stays listed under the title Claude gave it. Click to go to it, or to reopen a closed one where it left off (`claude --resume`). Right-click to rename or remove it from the list; Claude's own files are left alone.
- **Phone access.** New Claude sessions connect to Claude Code's Remote Control through its startup setting (the `--remote-control` flag makes claude.ai announce every session), so they show up on claude.ai/code and in the Claude app under your account, without phone notifications (`automation.phoneAccess`, `phoneNotifications`). Their transcripts are then stored by Anthropic while connected. `claude -p` is left out.
- **Easier reading.** Roomier line spacing and margins, a floor on contrast for faint text, and lines of at most 100 characters while Claude runs (`terminal.lineHeight`, `minimumContrast`, `agentMaxColumns`).
- **Browser panes** that scripts can drive: `mfld browser open|snapshot|click|fill|wait|screenshot ...`
- **CLI and named pipe** with cmux's own method names (`workspace.create`, `surface.split`, ...). `mfld help`.
- **Restore.** Layout, folders, scrollback, browser pages and Claude sessions (`claude --resume`) come back after a restart.

## Shortcuts

Cmd became Ctrl+Shift, so plain Ctrl+letter still goes to the shell.

| | |
|---|---|
| Ctrl+Shift+N / T | New workspace / tab |
| Ctrl+Shift+D / E | Split right / down |
| Ctrl+Alt+arrows | Move between panes |
| Alt+Shift+arrows, Ctrl+Shift+= | Resize pane, even out all |
| Ctrl+1–9, Alt+1–9 | Go to workspace, tab |
| Ctrl+Shift+U / I | Jump to latest unread / notification list |
| Ctrl+Shift+M | Minimize pane |
| Ctrl+Shift+L | Browser split |
| Ctrl+Shift+P | Command palette (lists everything else) |
| Ctrl+Shift+W, Ctrl+Alt+W | Close tab, workspace |
| Ctrl+, | Settings file |

Ctrl+click opens links. Shift+Enter makes a new line in Claude. Right-click **+** to pick a shell.

## Settings

`%USERPROFILE%\.config\cmux\cmux.json`, with comments allowed. Font, colors and cursor are also read from `~/.config/ghostty/config`. Sounds are off by default.

## Differences from cmux

Not included: Claude Teams, Codex and other agents' hooks, SSH workspaces, cloud machines, the feed, workspace groups, multiple windows, `cmux.json` layouts and notification hooks, browser cookie import, network mocking, themes command, auto-update.

- Links that ask for a new window open as a tab, so sign-in popups that talk back to their opener may not finish.
- While a menu or the palette is open, browser panes are hidden. Web views always draw on top.
- Any program running as you can use the pipe. `"automation": { "socketControlMode": "off" }` turns it off.

## Build and test

    npm install
    npm run build
    bash scripts/cargo.sh build --workspace --release
    bash scripts/package.sh

| | |
|---|---|
| `bash scripts/cargo.sh test --workspace` | Unit tests, and real shells without a window |
| `npm test` | Interface logic |
| `node scripts/e2e-{ui,browser,session,agents,tidy}.mjs [release]` | The real app in a throwaway profile |
| `node scripts/e2e-claude.mjs [release]` | One real, short Claude turn |

Smart App Control sometimes blocks a freshly built program (os error 4551). `scripts/cargo.sh` rebuilds that piece and tries again; it does not touch the security setting.

## Layout

    crates/core   state, split tree, ConPTY, screen, API, pipe, session
    crates/cli    mfld.exe and the claude shim
    src-tauri     window, browser panes, toasts
    src           interface

GPL-3.0-or-later, like cmux. The icon is Manifold's own (`design/icon.svg`).
