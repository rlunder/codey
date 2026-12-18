<p align="center"><img src="assets/icon/io.github.codey.svg" alt="codey" width="128"></p>

# codey

**A terminal made for Claude Code, on the Linux desktop.**

codey is a GTK 4 / libadwaita terminal where every tab is a [Claude Code](https://docs.claude.com/en/docs/claude-code) session. Tabs come back after a restart, with their sessions resumed, and a panel beside the terminal (the *stage*) shows what Claude makes: screenshots, mockups, pages, video, and questions you answer with a click.

![codey: Claude Code in the terminal, with its question and mockups on the stage](assets/screenshot.png)

- **Tabs are sessions.** Close the window and open it again: every tab is back, each resuming its session in its folder. Tabs show the session's name and a spinner while Claude works, and a tab that finishes while you look elsewhere is marked.
- **The stage.** Claude gets tools to put images, video, HTML, PDF and Markdown on a panel next to the terminal, to ask you to choose between options (with a picture each), and to take your notes: mark a spot on an image, write a note, and it goes into Claude's prompt.
- **Code and pictures inline.** When Claude links to code, the lines show right in the conversation with its comment beside them; one click opens the file. Stage entries can sit inline in Claude's reply too.
- **Files and changes.** A files panel shows the repositories the session works in and everything the branch has changed, as files or as a diff, plus a Claude folder with what Claude reads: its memory, the CLAUDE.md files and settings.
- **A shell next to Claude.** A terminal panel per tab, in the tab's folder.
- **Sessions menu and search** over all your Claude Code sessions, including what was said in them, and an optional GNOME Shell extension with the tabs in the top bar.

codey is an independent project, not made by or affiliated with Anthropic. It runs the `claude` command you already have and doesn't change how Claude Code works outside codey. It's open source under the [MIT license](LICENSE).

## Install

### Requirements

- **Linux** with a recent GTK desktop: **GTK 4.18, libadwaita 1.6, VTE 0.76 (GTK 4) and WebKitGTK 6.0 2.48** or newer. Debian 13, Ubuntu 25.04, Fedora 42 and later have them. Developed on GNOME under Wayland; X11 works too.
- **[Claude Code](https://docs.claude.com/en/docs/claude-code)** installed, with `claude` on your `PATH` and logged in. codey starts `claude` through your login shell (`$SHELL -ic`), so a `claude` installed with nvm is found too.
- **Optional:** [`gh`](https://cli.github.com) logged in, for GitHub pull requests and issues, and [`jira`](https://github.com/ankitpokhrel/jira-cli) configured, for Jira issues (see [References and plug-ins](#references-and-plug-ins)). Each is used only if it's there.
- **Optional:** `ffmpeg` (preview frames for videos on the stage) and `git` (the files panel's branch and changes; you have it already if you use Claude Code on repositories).

### Download

The quickest way, for your user only (no root), and codey can update itself:

```sh
curl -fsSL https://github.com/rlunder/codey/releases/latest/download/codey-install.sh | sh
```

The script downloads the latest release's tarball, checks it against its checksum (and its signature, if [`minisign`](https://jedisct1.github.io/minisign/) is installed), stops with the command to run if libraries are missing, and then installs it like the tarball below.

Or get codey from the [latest release](https://github.com/rlunder/codey/releases/latest) yourself. Pick one:

- **The tarball, for your user only (no root), and codey can update itself:**

  ```sh
  tar -xzf codey-*-x86_64-linux.tar.gz
  ./codey-*-x86_64-linux/install.sh
  ```

  This puts `codey` in `~/.local/bin` and adds it to your app grid. `~/.local/share/codey/install.sh --uninstall` removes it again (a copy kept for that).
- **Debian and Ubuntu:** `sudo apt install ./codey_*_amd64.deb`
- **Fedora:** `sudo dnf install ./codey-*.x86_64.rpm`

The packages pull in the libraries codey needs. Each file has a minisign signature (`.minisig`) and a build provenance record, and `SHA256SUMS` lists the checksums.

### Build from source

You need **Rust** 1.85 or newer ([rustup](https://rustup.rs)) and the libraries' development files:

```sh
# Debian / Ubuntu
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev libvte-2.91-gtk4-dev libwebkitgtk-6.0-dev
# Fedora
sudo dnf install gcc pkgconf-pkg-config gtk4-devel libadwaita-devel vte291-gtk4-devel webkitgtk6.0-devel
```

```sh
git clone https://github.com/rlunder/codey.git
cd codey
cargo install --path . --locked
```

This puts `codey` in `~/.cargo/bin`. To start it from your desktop's app grid, add the launcher and the icons:

```sh
cp codey.desktop ~/.local/share/applications/
install -Dm644 assets/icon/io.github.codey.svg ~/.local/share/icons/hicolor/scalable/apps/io.github.codey.svg
install -Dm644 assets/icon/io.github.codey-symbolic.svg ~/.local/share/icons/hicolor/symbolic/apps/io.github.codey-symbolic.svg
```

The launcher runs `codey` by name, so `~/.cargo/bin` must be on the `PATH` your desktop session sees (rustup sets this up for login shells; log out and in once after installing Rust).

### Updating

codey checks GitHub for a new release once a day (turn it off under **Settings → Updates**). When there is one, the main menu button turns orange and the menu offers **Update to codey X…**:

- **Installed from the tarball:** **Update and restart** downloads the new tarball, checks its signature against the release key built into codey (and that the signature was made for this file of this version), runs its `install.sh`, keeps the old binary as `codey.old` next to the new one, and restarts codey once no tab's Claude is busy. Your tabs come back. If anything doesn't check out, nothing is changed.
- **Installed from a package:** install the new `.deb` or `.rpm` from the release page.
- **Built from source:** `git pull && cargo install --path . --locked` in your codey folder, then restart codey. From inside a codey tab, `codey restart` does it for you: it waits until every other tab's Claude is idle, then restarts on the new build (see [Restarting on a new build](#restarting-on-a-new-build)).

### Uninstalling

Remove the program the way you installed it (`~/.local/share/codey/install.sh --uninstall` for the install script and the tarball, your package manager, or `cargo uninstall codey` plus the launcher and icons you copied). Then, to remove what codey keeps:

```sh
rm -r ~/.local/state/codey ~/.cache/codey ~/.config/codey   # tabs, stage history, search index, settings
```

Your Claude Code sessions are Claude Code's own (in `~/.claude`); codey never deletes them.

## Getting started

Start **codey** from the app grid, or run `codey` in a terminal. The first tab starts a Claude Code session in your home folder.

- **New session:** Ctrl+Shift+T opens a new tab in the folder for new tabs (home unless set in Settings); Ctrl+Shift+O asks for a folder. From a shell, `codey .` opens a new session in the folder you're in (`codey <dir>` in any folder, relative or not; `codey --new` is the same). The arrow on the New session button opens the **sessions menu** (Ctrl+Shift+F): your open tabs, recent sessions and a search field. Click a recent session to resume it in a new tab.
- **Close a tab:** `/exit` in Claude, or Ctrl+Shift+W. Closing the *window* keeps the tabs for next time.
- **If Claude ends unexpectedly**, the tab stays with a note; Ctrl+Shift+R restarts the session.
- **Panels:** the slim strips at the window's edges have a button per panel, by the dock it is in: the **stage** (Ctrl+Shift+P), the **files** (Ctrl+Shift+E for all files, Ctrl+Shift+D for changes), a **terminal** (Ctrl+`), the **secrets**, and **GitHub** and **Jira** (your pull requests and issues). A panel opens in a dock beside or below the sessions; drag it by its tab or header to dock it anywhere else.
- **Let Claude use the stage:** sessions started in codey get codey's tools and are told about them, so just ask, for example *"sketch three options and let me pick"* or *"show me a screenshot"*. You can also put files there yourself: `codey show picture.png` from the terminal panel.
- **Point at things:** on a stage image, press **Mark**, drag a box and type a note; on a code card or link in Claude's reply, click to open the file on those lines.
- **Split sessions:** drag a session's tab onto the edge of another session to put it beside or below, onto its middle or its tab bar to join it there, or out of the window to give it a window of its own.
- **The main menu** (☰ at the top right, or F10) has the rest: Claude Code's commands and your own commands and skills for the current session, codey's commands, closed tabs to reopen, the panels and zoom, settings, the keyboard shortcuts, a codey check, restarting codey and About. See [the main menu](#the-main-menu).

Everything else is in the [reference](#reference) below. If something seems off, run `codey doctor`: it checks the Claude Code internals codey relies on and says what doesn't match.

## Keys

| Key | Action |
|---|---|
| Ctrl+Shift+T | New session in the folder for new tabs |
| Ctrl+Shift+O | New session in a folder you pick (also in the sessions menu) |
| Ctrl+Shift+W | Close tab |
| Ctrl+Shift+R | Restart an ended session |
| Ctrl+Shift+C / V | Copy / paste, in the terminal that has focus (Claude or the terminal panel) |
| Ctrl+Shift+P | Open or close the stage panel |
| Ctrl+Shift+E | Files panel on All files (again: close) |
| Ctrl+Shift+D | Files panel on Changes (again: close) |
| Ctrl+` | Open or close the terminal panel |
| Alt+← / Alt+→, mouse back/forward | Back and forward in the files panel |
| Ctrl+Shift+F | Sessions menu and search |
| Ctrl+Shift+A | List of all tabs (also the ▾ in the header) |
| Shift+Enter | Newline in the Claude prompt |
| Ctrl+PgUp/PgDn, Alt+1..9 | Switch tabs |
| Ctrl+= / Ctrl+- / Ctrl+0 | Zoom |
| F10 | Main menu |
| Ctrl+, | Settings |
| Ctrl+? | Keyboard shortcuts (the list in the app is made from the same table as the keys themselves) |

## Settings

**Settings** in the main menu (Ctrl+,) edits them; font and scrollback apply to open tabs straight away. They are kept in `~/.config/codey/config.json`, which you can also edit by hand (codey keeps keys it doesn't know):

```json
{
  "font": "Monospace 11",
  "claude_args": ["--enable-auto-mode"],
  "scrollback_lines": 100000,
  "stage_max_gb": 5,
  "stage_keep_per_tab": 10,
  "stage_orphan_days": 14,
  "stage_max_file_gb": 1,
  "inline_gaps": true
}
```

- `claude_args` are passed to `claude` in new tabs; restored tabs reuse the flags their session was started with.
- `new_tab_folder` is where new tabs start (empty means home, as does a folder that no longer exists). `codey .` and `codey --new` without a folder use the folder they were run from.
- `check_updates` turns the daily check for a new release on or off (see [Updating](#updating)).
- `plugins_off` lists plug-ins you turned off, by name (see [Plug-ins](#plug-ins)); Settings → Plug-ins has a switch for each.
- `stage_*` limit the stage's history on disk (see [the stage](#the-stage)).
- `inline_gaps: false` turns off the gaps codey opens in the terminal for inline stage entries and code cards: a code link on a line of its own is drawn as a short link, like one inside a sentence, and a stage entry's marker stays as text. Use it with Claude Code's full-screen mode (`"tui": "fullscreen"`): there the terminal has no scrollback, so the text a gap shifts above the top of the window can't be scrolled back to.

codey keeps its tabs in `~/.local/state/codey/tabs.json`. Each time the number of tabs drops, the previous state is saved in `~/.local/state/codey/history/<unix-time>.json` (the last 30); copy one over `tabs.json` while codey is closed to get those tabs back.

## GNOME Shell extension (optional)

`gnome-extension/` adds codey to GNOME's top bar (GNOME 50): a menu with your open tabs (with a "working…" mark), recent sessions, New session and Show codey, a count of working sessions on the icon, and one chip per codey tab next to it (yellow while working, orange when it needs you). Install it once, then log out and in (Wayland only looks for new extensions at login):

```sh
ln -s "$PWD/gnome-extension" ~/.local/share/gnome-shell/extensions/codey@rlunder
gnome-extensions enable codey@rlunder
```

(Run it from the `codey` folder you cloned.) The extension runs `codey --list-json`, `codey --session <id>` and `codey --new`, so `codey` must be on the desktop's `PATH`.

---

# Reference

## Tabs and sessions

- Every tab is a Claude Code session. On start, codey reopens the tabs it had, resuming each session with `claude --resume <id>` in its folder.
- Closing the window keeps the tabs. `/exit` (a clean exit) or Ctrl+Shift+W closes a tab.
- Sessions sit in the window's center, as tabs in groups that can be split side by side or one above another; each session keeps its place (column and row) across restarts. Drag a tab onto another window's tab bar or sessions to move it there (terminal, stage and the rest go along), or out of every window to open it in a new one. libadwaita only drags tabs out of a bar holding two or more, so a group's only tab uses codey's own drag (it can move to any group, but not out into a new window). A window whose last tab closes closes too. Closing the last window keeps every window's tabs for the next start; closing any other window closes its tabs.
- If Claude ends any other way (crash, killed), the tab stays with a note; Ctrl+Shift+R restarts the session. Such tabs are still saved.
- Tab titles are session names. A spinner shows while Claude works; a tab that finishes while you look elsewhere is marked for attention.
- `/clear` and `/resume` are followed: the tab keeps whatever session it shows.
- Shutdown-safe: saving stops when logind announces a shutdown (`PrepareForShutdown`), and tabs are never dropped while systemd is stopping.
- A session that is already running somewhere else (another terminal) is never resumed a second time: its tab shows a note instead, and Ctrl+Shift+R starts it once you've closed the other one. `codey --session` refuses such sessions too.
- Claude runs through an interactive `$SHELL -ic`, so PATH (nvm) and the rest of your shell setup apply even when codey starts from the desktop. Claude Code session variables inherited by codey itself are dropped.

## How codey follows Claude Code

codey starts every `claude` with `--settings` holding hooks (`SessionStart`, `UserPromptSubmit`, `Stop`, `StopFailure`, `Notification`, `SessionEnd`, plus `PreToolUse`, `PostToolUse` and `PostToolUseFailure` on the edit tools and Bash for [the files panel](#the-files-panel)) that run `codey hook <event>`. They are added to your own hooks, not instead of them. The hooks are the main source: session id (follows `/clear` and `/resume`), the folder the session started in (taken from `SessionStart` only when Claude Code starts; after `/clear`, `/resume` or a compaction the hook reports the folder the session is in by then, which is not its project. When the tabs are loaded, a tab whose transcript began in another folder is set back to that folder, if Claude Code filed the transcript under it), the transcript path, and busy / idle / waiting-for-you. A permission prompt can only come mid-turn (between `UserPromptSubmit` and `Stop`), while the tab is already busy, so `Notification` never changes busy/idle; it only marks the tab for attention. That keeps a tab waiting on a prompt busy (notes never answer a prompt, restart waits for it) and an idle reminder idle, without reading the message text. Notes are pasted, Enter follows 500 ms later, and Enter is repeated once if no `UserPromptSubmit` arrived.

Hook events are only accepted from the tab's own claude: `codey hook` reports the nearest `claude` process above it, and events from other claudes started inside a tab (agents, `claude -p` runs, which inherit `CODEY_TAB`) are ignored. If the sessions file for a tab's exact claude pid names a different session than codey has, codey takes the sessions file's and reports it in `codey doctor`. Closing a tab terminates its claude (SIGTERM, SIGKILL after 3 s).

Undocumented internals are only used to fill gaps:

| Internal | Used for |
|---|---|
| `~/.claude/sessions/<pid>.json` | your `/rename` names as tab titles; the "already running in another terminal" guard; status of sessions outside codey; fallback if hooks stop arriving. Claude Code writes it once a session starts working; until then codey takes a resumed session's id and name from its command line |
| `~/.claude/projects/*/<id>.jsonl` | folder and title for sessions reopened by id from the menu; the recent list; session search (message text) |
| `CLAUDECODE`, `CLAUDE_CODE_*` env vars | removed so sessions started from inside a Claude session save their transcripts |

**Self-checks:** at startup codey checks these internals (fields, formats, the `claude` version), and while running it checks that hooks arrive and agree with the sessions files. Problems show as a banner in the window (Details lists them), as a warning in the GNOME menu, and in `codey doctor`, which works with or without a running codey.

## Tabs in the header and in the top bar

codey's tabs sit in the window's top bar, over the sessions they belong to: with sessions split side by side, each column's tabs are over that column and follow its divider. A group of sessions with another group above it has its tab bar above its sessions instead. Tabs are equal in width and outlined. The ▾ in the header (Ctrl+Shift+A) lists all of a window's tabs with their status. The GNOME extension also shows them as chips in the screen's top bar, right next to codey's icon: one per codey tab, with a dot (yellow working, orange needs you, grey idle) and the active tab highlighted. Click a chip to jump to that tab. Chips show only while codey runs.

## Sessions menu and search

The arrow on the New session button (or Ctrl+Shift+F) opens the same menu as the GNOME extension: open tabs with status, recent sessions, and a search field. Plain search matches session names (your `/rename` name or Claude's title), folder and id. **Deep** searches what was said: your messages and Claude's replies, without tool output or system text, showing match counts and a snippet. Click a result to switch to its tab or open it. The extension's menu has the same field and a Deep switch. From a shell: `codey search [--deep] [--json] <words>`.

Search runs on an index in `~/.cache/codey/search` (private: 0700/0600): the conversation text of each session, updated incrementally (only new bytes are read) at startup and on every search. It mirrors Claude Code's session files: when Claude Code deletes a session (by default after ~30 days), its index entry is deleted on the next update.

## Closing tabs from a session

`codey close --fresh` closes every other tab whose session was never used (nothing typed, no transcript); `codey close --title <name>` closes the tab with that title. The tab that runs the command is never closed.

## Restarting on a new build

`codey restart [note]`, run from inside a codey tab (Claude can do it after building and installing codey), waits until every other tab's Claude is idle (a banner across the window names the busy tabs and has a Cancel button; `codey restart cancel` also drops it), then saves the tabs, closes them, and replaces the running codey with the installed binary. All tabs come back and resume their sessions; the tab that asked is resumed with a note as its initial prompt (`claude --resume <id> "<note>"`, default: "[codey] codey restarted on the new build; carry on where you left off."), so the session continues by itself. Claude runs it only after any startup dialog (like the folder-trust prompt in your home folder) is answered.

## The main menu

The ☰ button at the top right (F10). It is rebuilt every time it opens, so commands, skills and closed tabs are current.

- **Session commands** type a command into the current tab's Claude prompt and send it: compact, clear, rewind, change model, rename, context usage, usage and limits, then your own commands and skills. Those come from `~/.claude/commands` and `~/.claude/skills`, the project's `.claude/commands` and `.claude/skills`, synced skills, and enabled plugins (a submenu per source). If the prompt already holds text you typed, codey asks first: **Cancel** (the default), **Send together** (your text and the command as one message), or **Clear and send** (only while Claude is idle, since the Ctrl+C that clears the prompt also interrupts a turn; the command is typed once the screen shows the prompt empty). Claude Code's grey placeholder doesn't count as text: with the cursor right after `❯`, the prompt is empty.
- **codey commands** are `codey open`, `show`, `watch` and `demo` without the terminal, plus New session in folder.
- **Reopen closed tab** lists tabs from the saved history (`~/.local/state/codey/history/`) whose sessions aren't open, most recently closed first, and opens one with its name, folder, stage and panels.
- **Check codey** runs `codey doctor`'s checks and shows the report; **Restart codey** restarts onto the installed build (as soon as busy tabs are idle, like `codey restart`).

**Arguments.** A command that takes arguments asks for them in a form first, and helps fill it in:

- **Files:** completion from the tab's folder (git's file list in a repository) and from files used before, as you type; Choose… opens a file picker. The run button waits until the path names a real file.
- **Line ranges:** bounded by the chosen file's length.
- **Choices** (the model, how to present on the stage) are lists.
- **Text:** completion from earlier values for the same command (kept in `~/.local/state/codey/arguments.json`) and from the alternatives an `argument-hint` lists, like `[scope: all | rest | graphql]`. Rename starts with the tab's name.

The line at the bottom of the form is the command it will run. Commands without arguments run straight away.

## Themes

**Settings → Terminal → Theme** picks codey's colours, and the change shows at once in every tab: the Claude terminal, the terminal panel, the selected tab, and the stage and files panels with the code they show, highlighted in the theme's palette. The default theme, codey, leaves the panels and code to follow the system's light or dark. Pages shown on the stage keep their own colours. Built in: codey (the default), Catppuccin Latte and Mocha, Dracula, Gruvbox Dark, Nord, Solarized Dark and Light, and Tokyo Night. The choice is `theme` in `~/.config/codey/config.json`.

Your own themes are JSON files in `~/.config/codey/themes/` (the folder button beside the list opens it). The file's name is the theme's name unless it has a `name`; one named like a built-in theme replaces it. Reopen Settings to see a new file in the list.

```json
{
  "foreground": "#f2d8c9",
  "background": "#1b1210",
  "cursor": "#ff8a4c",
  "selection": "#4a2a1e",
  "palette": ["#2a1a16", "#ff5f56", "#9bd16b", "#ffb347", "#6fa8dc", "#d98fd0", "#6fd0c0", "#e8cfc0",
              "#6b4a3f", "#ff7b72", "#b5e48c", "#ffd27f", "#8fc1f0", "#f0a8e6", "#8fe6d8", "#fff1e8"]
}
```

`palette` is the 16 ANSI colours: black, red, green, yellow, blue, magenta, cyan, white, then their bright versions. `cursor` and `selection` are optional. Whatever a file leaves out or gets wrong comes from the default theme. Claude Code draws much of its screen in colours of its own, so with a light theme also pick a light theme in Claude Code (`/theme`).

A theme can also shape the tabs and name the colour that marks things:

```json
{ "accent": "#ff8a4c", "tabs": { "style": "pill", "radius": 10, "height": 34 } }
```

`style` is `attached` (joined to the terminal, the default), `pill` or `underline`. **Settings → Terminal → Tabs** overrides the theme's style.

**A tab's colour and glyph.** Right-click a tab to give it one of the theme's six colours, shown as a dot before its name, or a glyph: a character or two before its name, such as `★`, an emoji or a Nerd Font icon. Both are saved with the tab.

**Opacity.** Settings → Terminal → Opacity makes the terminal's background see-through, down to 30 %; the top bar and the panels stay solid. Blur behind the window is the compositor's to add (in KDE, the Blur desktop effect).

**Hide the top bar.** With this setting on, the top bar is hidden and slides over the terminal while the pointer is at the window's top edge. It stays while one of its menus is open.

## The stage

Each tab has a pane next to the terminal called the stage, where Claude shows its work as it goes: images, video, HTML, PDF, Markdown, text.

- Claude puts things there with its `show`, `watch` and `ask` tools (and opens files in the files panel with `open_file`). codey starts every session with `--mcp-config` pointing at `codey mcp`, so sessions inside codey get these tools, plus instructions telling them to use the stage, and nothing else changes for sessions elsewhere. From Bash: `codey show <file> [--title T]`, `codey watch <file>`, `codey ask <question> <option> <option> ...` (option: `label` or `label::image.png`), `codey sort <spec.json>` (prints the result), `codey open <file>[:line[-end]] [--note N]`. Tabs carry `CODEY_TAB` and `CODEY_SOCKET` in their environment.
- **History strip:** every `show` adds an entry. The file is snapshotted (videos copied), so an output that's later overwritten stays in the history. History is kept per tab across restarts, in `~/.local/state/codey/media/<key>/`. `watch` entries are marked LIVE and reload when the file changes.
- **Thumbnails:** images show themselves; HTML, PDF and Markdown entries get a preview snapshot of the stage the first time they're displayed (new entries straight away, older ones when clicked); videos get a frame grabbed with `ffmpeg` when added (no `ffmpeg`, no video preview).
- **Cleanup:** the whole history stays under `stage_max_gb` (default 5). When a `show` goes over, the oldest snapshots across all tabs are deleted first, except the last `stage_keep_per_tab` (default 10) entries of each open tab. A cleaned-up entry stays in the strip as "expired", with its number, title and note. Closing a tab marks its history orphaned; orphans are deleted after `stage_orphan_days` (default 14), and reopening the session (GNOME menu or `codey --session`) within that time brings the history back, because history is linked to the sessions that used it. Files over `stage_max_file_gb` (default 1) aren't copied: they're shown in place, except videos outside `/tmp`, which are refused (WebKit's sandbox can't play them in place). Cleanup runs at startup and after each `show`; the STAGE label's tooltip shows the total.
- **Mark:** on an image or video, press Mark, drag a box and write a note. Other entries get a plain note. The note goes into Claude's prompt as `[codey] <name> on #N "title" (region x, y, w×h px): text`, with the file paths. It's submitted only when Claude is idle and the prompt is empty; otherwise a banner shows it waiting, and Send now pastes it (pressing Enter only when the prompt is empty).
- **Compare:** with an image showing, press Compare and click another image for a split slider. Ctrl+click two thumbnails also works.
- **Sort:** when an answer is many items that each need your decision, Claude's `sort` tool puts them on the stage as a page, every item already placed where Claude suggests, with its reason. Three layouts:
  - **Bags:** columns you drag items between (Shift/Ctrl-click selects several, 1–9 sends the selection to a bag, arrows move between items); **+ Add a bag** makes one of your own. Items you moved get an orange edge, and whatever you just moved flashes where it landed.
  - **Rank:** one list to reorder (drag, or Alt+↑/↓); while dragging, a dashed gap shows where the item lands and the other rows slide aside. Arrows show moves from Claude's order. A dashed line (such as sprint capacity) stays after the same number of items until you drag the line itself.
  - **Table:** one choice per row among a few columns (click, or 1–9 on the selected row); an outlined circle marks Claude's pick you changed. **+ Add a choice** adds a column of your own, such as Discuss.

  In every layout N (or a double-click) adds a note to an item, Ctrl+Z undoes, references are clickable for their card and file links open in the files panel. **Done** sends the result to Claude: where each item ended up, what you changed and your notes. **Save for later** sends what you have so far, marked unfinished, and keeps it in the entry: opening it again from the history shows your sort as you left it, and pressing Done then sends the result to Claude's prompt as a note. A finished sort reopens locked. The spec (`title`, `layout`, `bags`, `items` with `id`, `title`, `detail`, `why`, `bag`, `refs`, `path`, `line`, and `limit` for rank) is described in the tool; `codey sort spec.json` does the same from Bash.
- **Ask:** Claude's question appears as a panel at the bottom of the stage, so you can keep browsing the history while you decide. When the options have images, the stage shows them side by side, large, while the question is open (**Show the options large** brings them back after browsing); click an option in the panel to answer. The entries the question was about (`about`; by default the one on the stage when asked, or none when the options have images) get a red **DECIDED** stamp on their thumbnail, and the title shows the answer; nothing is hidden or reordered.
- **Theme:** codey follows the system light/dark setting (the terminal stays dark). The stage page, Markdown and text documents follow it too, and the MCP instructions tell sessions to make their own stage pages theme-aware.
- **Panels, IDE style:** the stage, the [files](#the-files-panel), a [terminal](#the-terminal-panel), the [secrets](#the-secrets-panel) and a panel for each [plug-in](#plug-ins) that has one dock around the sessions. There is one of each per window, showing the session in front: the one last focused, so with sessions split side by side the panels follow the one you work in. Each button on the **panel strips** (curtains icon for the stage, folder for the files, a terminal icon for the shell, a key for the secrets, and each plug-in's own icon) opens its panel, in front of the others in its group, and closes its dock when the panel already shows; the open panels' buttons are highlighted. A button sits on the strip by its panel's dock: the right dock's on the strip at the right edge, the left dock's at the top of a strip at the left edge and the bottom dock's at that strip's foot; the left strip is there only while it has buttons. A dock on the left, right and bottom edge of the window holds groups of panels, split side by side and above one another as deep as you like, as in Rider or Visual Studio; a group of two or more has a tab per panel, and then the panels' headers leave out the name the tab shows. A group's tab row scrolls when its tabs don't fit, so tabs never hold a dock wider than you set it. A panel opens in its dock the first time (the terminal at the bottom, the others on the right). Drag a panel by its tab or its header (for panels drawn as a page, the stage and the files, the page hands the drag to codey): near a window edge or onto a strip to dock it outermost along that edge (a full-height column at the side, a full-width row at the bottom), onto a group's middle to join it, onto one of a group's sides to split it there (left or right puts the panel beside the group, top or bottom above or below it). While you drag, the place it would land lights up. A dock whose last panel leaves closes. Drop a panel outside the window, or right-click its strip button, and it gets a window of its own, for a second screen: it still shows the session in front, closing it hides the panel, its button opens it again, and dragging its header back into the window docks it. Drag the line beside a dock to resize it, and the lines between its groups to share it out; a split keeps its share as the dock or window changes size. Where every panel is docked (each group's place in its dock's splits, saved as a path like `h1/v0`), which docks are open and their sizes are saved per window. When Claude shows something or asks, its panel comes forward (and its dock opens) for the session in front; it goes back after 20 s for something shown (not while the pointer is on it), when the question is answered, or when you click into the session, leaving the docks as they were. Questions and secret requests for a session that isn't in front wait until it is. Ctrl+Shift+P opens and closes the stage, Ctrl+Shift+E the files on All, Ctrl+Shift+D on Changes, Ctrl+` the terminal. Every panel has the same header, styled like a top bar (shared `assets/panel.css`; the native panels draw the same look in GTK): its name, a subtitle, its own actions and a close button. Panel pages share `float::PanelPage` (page install, message handler, scripts queued until ready). The docks are codey's own (`src/dock.rs`): split panes around a center grid of libadwaita tab views, each dock a tree of splits over panel groups; while something is dragged over the window, a layer over the sessions and panels takes the drop, so the tab views and web pages don't.
- **Toasts:** with the stage undocked, `show` defaults to a toast: a card in the top-right of the tab with the image, a playing video clip or a scaled-down page, a title and a caption. It fades after 7 s (paused on hover); at most three show at once; clicking one opens that entry in the stage. Every toast is also in the stage history. Toasts never take keyboard focus.
- **Quiet:** the bell button in the header silences toasts and pop-ups from Claude for the tab (questions still pop up, since they need an answer).
- **Inline items (prototype):** a line `⟦codey:#N⟧` in Claude's reply stays one line for Claude Code, but codey hides the marker's text, opens a gap under it and draws stage entry N there: images as they are, videos playing muted on a loop with GTK's controls on hover (play/pause, seek, volume; paused automatically while the marker is off screen, and a video you pause stays paused), pages and documents as their preview thumbnail; at most 320 px high and 60 % of the width. Text above the marker is drawn shifted up by the gap, so the newest output stays where Claude Code put it; but while there are empty rows below the marker (the space above the prompt box in a short session), the text between the gap and them moves down into them instead, so nothing scrolls out of view needlessly. The item is the entry's snapshot, so a file overwritten later doesn't change it. An entry marked more than once shows at its newest marker. Clicking the item (outside a video's controls) opens the entry on the stage; anywhere else, the gaps close while the button is held so text selection lines up, and open again on release. The MCP instructions teach sessions the marker. Videos decode in software: GStreamer's NVIDIA decoders stall inside GTK on this driver, so codey ranks them out in its own process at startup (`src/gst.rs`); the stage and programs in the terminal keep them.
- **Code links:** `⟦codey:path:12-20 "comment"⟧` in Claude's reply (path relative to the tab's folder or absolute; the lines and the comment are optional). On a line of its own, codey hides the marker's text and opens a gap under it with a card: the file and range, the lines highlighted in the panel's dark theme (up to 16, then "… N more lines"), and the comment as a speech bubble; the card follows the file when it changes. Inside a sentence, the marker's cells are covered and a short underlined link (`file.rs:12-20`) is drawn in its place, with the comment as its tooltip; the rest of the row is drawn moved left to close up the marker's leftover width (Claude Code still owns the line, so its end is left ragged). A click on either opens the files panel on the file with the lines marked and the comment in a bubble under them. The MCP instructions teach sessions the marker (`src/codelink.rs`, drawn by `src/gapview.rs`).
- Safety: pages on the stage can't read files from script and have no network (all requests go to a dead proxy). Messages from the stage page need a token that shown pages can't read. WebKit's sandbox can read only `/tmp` and codey's media folder, which is why videos are always copied.
- `CODEY_DEBUG=1` logs every message the stage page sends and every hook event. Without restarting: `codey debug js '<expression>'` evaluates in your tab's stage page (e.g. `codey debug js 'mode'`; `--panel files` for the files panel), `codey debug errors` lists script errors the page reported, `codey debug screen` prints the tab's terminal text, `codey debug feed <text>` writes text into the tab's terminal display (`\n` for line breaks; display only, nothing reaches the program), `codey debug type <text>` sends text to the program as if typed (`\n` is Enter), `codey debug cursor move|click|hide '<target json>' [ms]` drives the demo pointer (targets as in [demo scenes](#demo-scenes-and-recordings)), `codey debug record <file.mp4> [fps]` and `codey debug record stop` record the window (as in [demo scenes](#demo-scenes-and-recordings)), and `codey debug shot <png>` renders the whole window to a PNG (waiting a frame or more while a page is being resized, which renders empty), plus `<name>-popoverN.png` for each open popover (rendered by GTK with the real theme, which Broadway does not match). `codey debug --help` lists them.
- Cancelling the call on Claude's side removes the question. The MCP server handles calls concurrently, so a pending `ask` never blocks `show`.

## The files panel

One panel (folder on the panel strip) for the files of the repositories the tab works in and what their branches change. Every folder is a top node in the tree, with its branch and base beside its name (`feature-y vs feature-x`, or `master · uncommitted`); the tab's own folder comes first and starts expanded, the others follow by name, collapsed. The header's subtitle names the single folder and its branch, or the number of folders.

**Which folders:**

- **Which repositories:** the tab's folder, if it's in one, plus every repository Claude edits a file in or changes with a command. codey learns edits from a `PostToolUse` hook on the edit tools (Edit, Write, MultiEdit, NotebookEdit), and for tabs that predate it reads them from the session's transcript once. For Bash, a `PreToolUse` hook notes the state (HEAD, status, changed files' sizes and times) of every repository the command names that the tab doesn't list yet: its working folder, `cd` and `git -C` targets, and absolute or `~` paths. After the command (`PostToolUse` or `PostToolUseFailure`), the ones whose state changed join the list, so `sed -i` or `git switch -c` in another repository adds it and a `git log` there doesn't. The list is kept in the tab record, most recently edited first; each one is a top node in the tree. A command that changes a repository only through a relative path from a folder it doesn't name isn't seen.
- A tab whose folder isn't in a repository lists its folder. Outside a repository the panel walks the folder, skipping hidden folders, `node_modules`, `target`, `bin`, `obj`, and stops at 20,000 files.

**The Claude folder** comes first in All, marked with Claude's icon and collapsed at the start: what Claude Code reads for this tab besides the code, to look at (open a file in your editor to change it). Three groups:

- **Memory:** the tab's memory folder, `~/.claude/projects/<project>/memory`. The project is the main checkout of the tab's repository (worktrees share it), or the tab's folder outside a repository, with every character but letters and digits as `-`, as Claude Code names it. `MEMORY.md` comes first, then the memories, each with the `description` from its header beside its name. Claude Code loads only the first 200 lines or 25,000 characters of `MEMORY.md` (checked against Claude Code: a 121-line index of 30,000 characters was cut at line 101). Past that, the group shows a warning with how many lines Claude never reads, and clicking `MEMORY.md` opens it at the first unread line with the rest marked.
- **This project:** the `CLAUDE.md`, `CLAUDE.local.md` and `.claude/CLAUDE.md` files in the tab's folder and the folders above it, and the repository's `.claude` folder (settings, rules, agents, commands, skills) and `.mcp.json`.
- **All projects:** `~/.claude/CLAUDE.md`, `settings.json`, `settings.local.json`, and the rules, agents, commands and skills there.

Files created or changed since the tab's `claude` started are marked **A** or **M**, and the groups and the folder get a dot. The filter finds these files too, as `Claude/<group>`. Code links and `codey open` on one of them open it inside the Claude folder. The `codey-file:` scheme serves exactly the listed files from there, nothing else under `~/.claude`.

**Pull requests and issues:** under each repository's name, a line shows what the [plug-ins](#plug-ins) know about its branch: its Jira issue with its status, and its pull request with its state, ✗/●/✓ counts of failed, running and passed checks, and the number of unresolved review comments. Clicking it opens a short summary under it in the tree (the failed and running checks, and the review comments, each opening its file at its line with the comment as a bubble) and the details in the preview pane:

- **The issue and the PR** as cards, with their facts, mentioned references (click for their card), and Open in GitHub or Jira.
- **Checks:** failed ones with their errors (GitHub's check annotations, each a link to its file and line, or else the error lines of the job's log), running ones, and the passed ones folded.
- **Review comments** that aren't resolved, each with its file and line as a link.
- **Add to prompt** on the issue, the PR, each failed check (with its errors) and each comment, and **Add all to prompt** for the lot.

The line follows the tab badges' schedule while the panel is open; errors are fetched only when the details are opened, and ↻ in the details asks again. Clicking the line again closes the summary and the details.

**The list** has two views, switched above it:

- **All** (Ctrl+Shift+E): the tree of what git lists (tracked and untracked files, not ignored ones). Files the branch changes are marked **A** new, **M** modified, **R** renamed, and folders holding changes get a dot. The markers mean the same set as Changes: on a branch they include committed changes, not just `git status`.
- **Changes** (Ctrl+Shift+D): each repository's changed files with +/− counts under its node, after a summary (files, lines, the commits on the branch, or the uncommitted note).

Top nodes sit in a tinted header band with a line above, marked with a branch icon (a git repository) or an outlined folder (a plain folder), so they don't read as folders in a common parent. Rows carry an icon in one fixed-size box: folders a closed or open folder, files a small badge with a label of up to three characters in their language's colour (`RS`, `C#`, `MD`, `{}`, `TS`, `IMG`, …; by extension, or by name for `.gitignore`, `Dockerfile`, `Makefile`, `LICENSE` and lock files), and a plain page for anything else. The toolbar beside the switch: **collapse all** (every folder in All, keeping the top nodes open; every node in Changes), **expand all** (every folder of every top node in All; every node in Changes), and **show the open file** (expands the tree to it and scrolls it into view). The filter box searches all folders at once, prefixing hits with their folder's name when there's more than one.

Pressing the key of the view that's showing closes the panel; the other key switches view. What counts as changed:

- **On a branch:** everything the branch changes since it left the branch it was branched from: its commits, plus uncommitted edits and new untracked files. git doesn't record the parent branch, so codey takes the reflog's "Created from X" when X is a named branch that still exists, and otherwise the branch whose fork point is fewest commits back on this branch's history (skipping branches built on top of this one and its own upstream; ties go to the default branch). The answer is cached per branch; ↻ works it out again.
- **On the default branch** (or detached, or with no default branch): the uncommitted changes, including new files, against HEAD.

**The view** of the selected file has two modes, switched in its header (only for changed files):

- **File:** the whole file, highlighted, with the change in its gutter: green bars on added lines, blue on modified ones, a red mark where lines were removed. It opens at the first change.
- **Diff:** the hunks, with old and new line numbers. Removed lines are highlighted as the old file and added and context lines as the new one, each hunk from a fresh state (what precedes it isn't in the diff, so a hunk that starts inside a block comment or string can colour its first lines wrong).

Picking from Changes opens Diff, picking from All opens File; a removed file only has Diff.

The filter box matches every word anywhere in the path (Enter opens the first hit, Esc clears). Selecting a file previews it beside the tree (stacked below it in a narrow panel). Drag the line between the tree and the preview to make the tree wider or narrower (double-click it to reset); the width is remembered per tab: text with line numbers (up to 2 MB) and syntax highlighting, Markdown rendered (in a sandboxed frame, scripts off) with a Source toggle, images on a checkerboard. Pages load the folder's files through codey's read-only `codey-file:` scheme, which serves only files inside the folders the tabs list (after resolving `..` and links): rendered Markdown is served as a page of its own at `codey-file:///…/file.md?render`, with GitHub's heading anchors (lower case, punctuation dropped, spaces as hyphens, repeats numbered), so relative images and links resolve against it as they do on GitHub. In that page, `#heading` links scroll to the heading (highlighted); a link to a file in the tab's folders opens it in the panel, at its heading for `other.md#heading`; a web link opens in the browser. The panel keeps a history of where you've been (files picked or opened, links followed, headings jumped to): the mouse's back and forward buttons, or Alt+← and Alt+→, step through it. Highlighting uses syntect with bat's grammars (via two-face, about 200 languages and formats, embedded ones included), picked by file name, extension (plus a few aliases: `.csproj`/`.props`/`.xaml` as XML, `.jsonc` as JSON, `.env` as shell, shader files as C) or the first line (`#!`). It is emitted as CSS classes, so one page carries Nord (dark) and GitHub (light) and follows the system theme. Nord because it leaves plain identifiers in the text colour: the C# grammar scopes every identifier as a variable, which One Half paints red. Fenced code blocks in rendered Markdown are highlighted the same way, by the fence's language (`rust`, `csharp`/`cs`, `json`, `sh`, …); blocks without one stay plain. Files over 1 MB or with lines over 4,000 characters (minified) are shown plain. Diffs over 2 MB are shown plain.

**Refreshing:** when a session starts, when Claude finishes a turn or edits a file, every 3 s while the panel is open, and with ↻ (which also works out the parent branch again). git only recomputes the diff when HEAD, the status or a changed file's size or time moved. git runs off the UI thread with optional locks off, so it never contends with Claude's own git commands. Large diffs are cut at 4 MB, and new files over 512 KB (or past the 200th) are counted but not shown.

Claude can point you at code: the `open_file` MCP tool (or `codey open <file>[:line[-end]] [--note N]` from a shell) opens the panel on that file in File mode, scrolled to the line or range with a mark on it and the note as a speech bubble under it (switching to All if the file isn't among the changes); a folder opens expanded. A file outside the tab's folders adds its repository (or, outside any, its folder) to the tree as a top node for the rest of the session. Markdown opened at a line shows its source.

## References and plug-ins

Pull requests and issues mentioned in a terminal are clickable: `DUT-1751`, `#1045`, `PR 1045`, `owner/repo#12` and GitHub links. A click opens a card with what the reference is:

- **For a pull request:** title, state, checks, review, branch, author and when it last changed.
- **For a Jira issue:** summary, status, type, priority, assignee, sprint and parent.
- **Mentions:** other references in the card (a PR's `DUT-1751`, an issue's parent and links). Click one to see its card, and the back arrow to return.
- **Related:** items other plug-ins find for it, such as the pull requests that mention a Jira issue.
- **Being worked on in:** the tabs whose branch is the PR's branch or contains the issue key. Click to go there.
- **Buttons:** open it in GitHub or Jira, or **Add to prompt**, which pastes a one-line summary into Claude's prompt without sending it.

Other links in a terminal (`http://`, `https://` and `file://`, and the hyperlinks programs print with OSC 8) open in the default browser with a click, in the session and in the terminal panel; a link a plug-in knows (a GitHub pull request's address) opens its card instead. A link ends before a space, a quote or a bracket, keeps a pair of parentheses of its own (as in Wikipedia's addresses), leaves out a full stop or comma after it, and still works when it wraps onto the next line. As with references, a plain click opens it; dragging selects text and Shift or Ctrl with a click doesn't open anything.

A bare `#1045` is looked up in the tab's GitHub repositories (the tab's folder and the repositories the files panel shows). A tab's own references show after its name on its tab and as buttons in the header: its branch's Jira key, and its open PR with ✓, ✗ or ● for passed, failed or running checks. Badges are refreshed per repository and branch, every 2 minutes for an open PR, every 30 seconds while its checks run, and three times less often for repositories no selected tab has.

### Plug-ins

codey itself knows nothing about GitHub, Jira, Kubernetes or Argo CD: all four are plug-ins. A plug-in is a folder with a `plugin.json` and a program in any language. The built-in ones (`plugins/github`, `plugins/jira`, `plugins/kubernetes` and `plugins/argocd`, Python scripts calling `gh`, `jira`, `kubectl` and `argocd`) each have a panel too: GitHub's lists your open pull requests, the ones waiting for your review, and this tab's repository's with their checks, with buttons to open, mark ready and merge (merge asks first); Jira's lists your issues by status: **This sprint** has yours in the open sprint, **All mine** every unresolved one assigned to you, sprint or not, with buttons to open and start them. Kubernetes only reads, and so does Argo CD unless you turn sync on (see [Environments](#environments-for-kubernetes-and-argo-cd)). The Kubernetes panel has a view per kubeconfig context: what needs attention (workloads not fully ready, failing or recently restarted pods), the warning events, each namespace's deployments, stateful sets and daemon sets with their pods, and the nodes; it gives Claude sessions `kubernetes_health` (the same summary as text for a context and namespace), `kubernetes_pod` (one pod's state, containers, events and last log lines) and `kubernetes_versions` (what is deployed, with its images). The Argo CD panel (through `argocd … --grpc-web`, on the CLI's current context, so it's on once you're logged in) shows the apps that need attention by what's wrong with them (degraded, missing, out of sync, with errors…), or all apps by project, each opening to its resources that aren't healthy or synced, with a button to open it in Argo CD; app names with their namespace, like `argocd/my-app`, are clickable, and sessions get `argocd_apps`, `argocd_app` and `argocd_diff`. All are packed into codey and unpacked to `~/.local/share/codey/plugins/` at start. Your own go in `~/.config/codey/plugins/<name>/`; one with a built-in's name replaces it. Plug-ins run with your permissions, so codey loads only these two places, never plug-ins from a project folder. **Settings → Plug-ins** lists them: each with a switch, and when expanded, why it isn't working (if it isn't), the commands it needs, the patterns it makes clickable, the line it adds to Claude's instructions and its folder. **Check again** there checks them all again, for example after you log in to `gh`, and picks up a plug-in you've just added. A plug-in you turn off isn't run at all. **Check codey** in the main menu lists them too.

```json
{
  "name": "github",
  "description": "GitHub pull requests and issues, through the gh CLI",
  "run": ["python3", "github.py"],
  "requires": [["gh", "auth", "status"]],
  "timeout": 20
}
```

`run` is started in the plug-in's folder, with the `PATH` of your interactive shell (so tools from brew or nvm are found when codey was started from the desktop). If any `requires` command fails, the plug-in is off. For each request codey starts `run`, writes one JSON object to its stdin and reads one JSON object from its stdout; `{"error": "…"}` is an error. Requests:

| `request` | Also sent | Answer |
|---|---|---|
| `patterns` | | `{"patterns": [regex, …], "instructions": text}`: what its references look like (PCRE; asked once at start), and optionally a line added to the instructions of Claude sessions in codey, such as which forms of its references are clickable. New sessions get the lines of the plug-ins that are on. It can also carry `"tools": [{"name", "description", "input"}]`, tools for Claude sessions, and `"panel": {"title", "icon", "views": [name, …]}`, a panel of its own (both below) |
| `lookup` | `ref`, `context` | `{"cards": [card, …]}`, more than one when a reference is ambiguous |
| `related` | `ref` (another plug-in's card id), `context` | `{"items": [{"ref", "label", "state"}, …]}` |
| `badge` | `repo`, `patterns` (its own) | `{"text", "ref", "refresh": seconds}`, or `{}` for none |
| `work` | `repo`, `patterns`, `detail` | `{"cards": [card, …], "refresh": seconds}`: what the branch is about, for the files panel. `detail` is true when the user opened the details, so slow parts (check errors) can be left out otherwise |
| `tool` | `tool`, `arguments`, `context`, `cwd` (the tab's folder) | `{"text": …}`: what the session gets back as the tool's result |
| `panel` | `view`, `context`, `cwd` | `{"summary", "tone", "groups": [group, …], "refresh": seconds}`: what its panel shows |
| `action` | `view`, `row`, `action`, `context`, `cwd` | `{"text", "tone"}`: a button on a row of its panel was clicked; `text` is shown in place of the summary |

`context` is `{"repos": [repo, …]}` for the tab, and a `repo` is `{"root", "branch", "remotes": {"origin": url, …}}`. A card is `{"kind", "id", "title", "state": {"label", "tone"}, "facts": [[label, value], …], "links": [{"label", "url"}], "refs": [reference, …], "branches": [branch, …], "note"}`. `tone` is `good`, `bad`, `warn`, `accent` or `neutral`. `branches` are the branch names, or parts of them, that mean someone is working on it. `note` is the line **Add to prompt** pastes: keep it short, such as the reference and title, since Claude can look up the rest. Cards from `work` can also have `short` (the chip's text, like `#1045`), `chip` (`[{"text", "tone"}]`, shown after the state), `checks` (`[{"name", "tone", "detail", "url", "note", "lines": [{"text", "path", "line"}]}]`) and `comments` (`[{"path", "line", "body", "author", "when", "note"}]`), paths relative to the repository. codey also scans `title` and `branches` with every plug-in's patterns for the Mentions row, so plug-ins needn't know about each other.

**Tools for Claude.** A plug-in that lists `tools` in its `patterns` answer gives them to the Claude sessions in codey, next to `show` and `ask`: `name` is letters, digits and `_`, `input` is the JSON Schema of the arguments (none when left out), and a session sees the tool as `<plug-in>_<name>`. A call reaches the plug-in as a `tool` request and is cut off after the plug-in's `timeout`. A session gets the tools of the plug-ins that are on when it starts; turning a plug-in off stops its tools for running sessions too. Settings → Plug-ins lists each plug-in's tools.

**A panel of its own.** A plug-in that gives a `panel` in its `patterns` answer gets a panel, docked and moved like the others, and a button on the panel strip with the `icon` of its `panel` (an icon name, or an SVG file in the plug-in's folder; one named `…-symbolic.svg` follows the theme's colours; a puzzle piece when left out). codey draws it from the plug-in's `panel` answer: a `summary` line coloured by `tone`, then groups that open and close. A group is `{"title", "summary", "state": {"label", "tone"}, "open", "rows": [row, …]}` and a row is `{"id", "title", "detail", "state": {"label", "tone"}, "note", "rows": [row, …]}`: a row with `rows` opens to them, `note` gives it a + that adds the note to Claude's prompt, and `open` says whether it starts open. A group or row can also have `actions`, `[{"id", "label", "tip", "confirm"}]`: each is a button, and clicking it sends an `action` request with the row's `id` (else its title) as `row` and the action's `id` as `action`, then asks for the panel again. With `confirm`, codey shows that text and asks first; an `{"error"}` answer is shown in a dialog. What you open or close stays that way; `id` (else the title) is what a row is remembered by. `views` are shown as buttons, for a plug-in with more than one thing to show (environments, say), and the chosen one comes as `view`. The panel asks again every `refresh` seconds (60 when left out, 5 at least) while it is showing, and with ↻.

#### Environments for Kubernetes and Argo CD

Without settings, the Kubernetes panel has a view per kubeconfig context and the Argo CD panel shows every app. A settings file for each can name your environments instead, so that the views are `dev`, `qa` and `prod` rather than cluster names, and so that Claude sessions are kept to the environments you choose. Both files are optional and independent; a team can share them, since they hold names only and everyone logs in to `kubectl` and `argocd` as themselves.

`~/.config/codey/kubernetes.json`:

```json
{
  "environments": {
    "dev": { "context": "my-cluster", "namespace": "my-app-dev" },
    "qa": { "context": "my-cluster", "namespace": "my-app-qa" },
    "prod": { "context": "my-prod-cluster", "namespace": "my-app", "tools": false }
  }
}
```

Each environment is a view of its `context`, of one `namespace` when it names one. The tools then take an `environment` in place of a context, and only those listed: one with `"tools": false` shows in the panel, but sessions can't ask about it.

`~/.config/codey/argocd.json`:

```json
{
  "environments": {
    "dev": { "projects": ["my-app-dev", "infra-dev"], "sync": true },
    "qa": { "projects": ["my-app-qa"], "sync": true },
    "prod": { "projects": ["my-app-prod"], "sync": true, "confirm": true, "tools": false }
  }
}
```

Each environment is a view of the apps in its Argo CD `projects`: those needing attention first, then all of them by project. The tools see only the apps of the environments listed, and none of one with `"tools": false`. `"sync": true` is what makes the plug-in more than read-only: the environment's apps get a **Sync** button (`argocd app sync`, without pruning) and a ↻ that compares with git again, and sessions get `argocd_sync` for them (unless `"tools": false`). The button asks first for an app with manual sync that has something out of sync, and always with `"confirm": true`.

After changing either file, **Check again** in Settings → Plug-ins picks up the views and tools; new sessions get the new tools.

## The terminal panel

A normal interactive shell (`$SHELL`) for the tab, started in the tab's folder the first time the panel opens. It keeps running while the panel is hidden, so Ctrl+` flips between Claude and the shell without losing what is in it. It uses the same font, colours, scrollback and zoom as the Claude terminal, and has `CODEY_TAB` and `CODEY_SOCKET` set, so `codey show` and `codey open` from it act on this tab. Exiting the shell closes the panel; the next open starts a fresh one. Closing the tab ends the shell.

## The secrets panel

Tokens, passwords and API keys for Claude's commands, kept in the GNOME keyring, and the place where Claude asks for them. **Claude never sees a value**, and the panel says so at the top along with how:

- Claude uses a secret with `codey secret run NAME[:ENV]... -- command args`: the value goes into that command's environment (as `ENV`, by default `NAME`), `{{NAME}}` in the arguments is replaced, and wherever the value appears in the command's output it is printed as `***`. A missing secret exits 3 with a hint to ask for it.
- When one is missing or expired, Claude calls the `request_secret` tool (or `codey secret request NAME --reason … [--description …] [--url …]`). The panel comes forward with Claude's reason, an **Open** button for the URL where you get a new value, and a password field; Claude gets back only `stored` or `cancelled`. `check_secret` (`codey secret check NAME`) asks you to type the value you expect and returns only `match`, `mismatch` or `missing`. Requests from one tab queue; when the caller goes away (Claude interrupted), its request disappears.
- `codey secret ls` lists names, descriptions, when each was set and, for JWTs, when it expires; `codey secret has NAME` exits 0 when it is stored. No command, tool, socket call or page returns a value.
- The panel is native GTK, not a web page, so no page script can read its fields. Values are handled only inside codey: the keyring, the clipboard, a comparison, a child's environment, and the JWT expiry check.
- This guards against accidents, not against a command written to leak a value: a program that encodes the value before printing it gets past the mask. Claude runs as you, so the keyring is as open to it as to you; keep the deny rules for keyring reads in Claude's settings.

The list shows each secret's name, description, when it was set, `expires in 20 min` or `expired` (in red) for JWTs and signed-in secrets, where a signed-in one signs in, and `used in this tab` once a command in this tab passed it to `codey secret run` (seen in the `PreToolUse` hook). Its buttons open the URL, copy the value (the clipboard is cleared after 45 s if it still holds it), enter a new value, and delete after a confirmation. **+** adds one.

**Secrets filled by signing in.** Switch on **Get it by signing in** when adding a secret (or in a secret's form) and give an OpenID Connect issuer, the client id, the scopes and, only for apps that need one, the name of another secret holding the client secret. **Sign in** fetches the issuer's `/.well-known/openid-configuration`, listens once on a loopback address, opens your browser on the sign-in page (authorization code with PKCE and a state check), and stores the access token as the secret's value, with its expiry. `offline_access` is added to the scopes; the refresh token is kept as a keyring item of its own that no command can reach. Without a redirect URI, codey listens on `127.0.0.1` on any port, which the app registration must allow (in Entra a *Mobile and desktop applications* redirect `http://localhost`); with one, such as `http://localhost:5173/callback`, it listens there and expects that path. `codey secret run` refreshes a signed-in secret that has expired or expires within two minutes, one process at a time per secret, before using it; if refreshing fails it exits 3 and tells Claude to ask with `request_secret`, which then shows the form as **Claude asks you to sign in**, with the saved settings folded away. Token requests go through `curl` with the body on stdin, so no code, token or client secret appears in a process's arguments.

Each secret is one keyring item in the default collection with the schema `<app id>.Secret` (`io.github.codey.Secret`) and the attributes `name`, `description` and `url`; a signed-in one also has `oidc_issuer`, `oidc_client_id`, `oidc_scopes`, `oidc_client_secret`, `oidc_redirect` and `expires`. Refresh tokens are items under `<app id>.Refresh`. Deleting a secret deletes its refresh token too. codey talks to the keyring over the Secret Service D-Bus API, so it needs no libsecret; a test instance with its own `CODEY_APP_ID` has its own secrets.

# Development

`cargo build --release` builds, `cargo test` runs the tests. `CODEY_APP_ID=io.github.codey.dev XDG_STATE_HOME=/tmp/x codey` runs a separate instance (own app id, own socket, own state) next to your real one, so codey can be tested from inside codey. To see its UI without a screen: `gtk4-broadwayd :7 &` and start it with `GDK_BACKEND=broadway BROADWAY_DISPLAY=:7`, open menus with `codey debug action sessions-menu` / `tab-list` / `main-menu` (`codey debug action session-cmd 3` passes a string target), type into the focused field of a form with `codey debug text`, open a reference's card with `codey debug ref DUT-1751`, pretend a release exists with `codey debug update 9.9.9` (to see the update menu and dialog), send real mouse clicks through the broadway page with headless Chrome's DevTools protocol (`Input.dispatchMouseEvent`), and screenshot `http://127.0.0.1:8087/` with headless Chrome.

**Making a release.** Once, run `packaging/make-release-key.sh` (needs `minisign` and `gh`): it makes the signing key, puts the public half in `assets/release-key.pub` (commit it; codey installs only releases signed with it) and the secret half in the repository's `MINISIGN_SECRET_KEY` secret. For each release: set the version in `Cargo.toml`, commit, and push a matching tag (`git tag v0.2.0 && git push origin v0.2.0`). The Release workflow builds on Debian 13 (so the binary runs there and on anything newer), packs the tarball, `.deb` and `.rpm` with `packaging/package.sh` (plus `codey-install.sh`, the one-line installer, with the release key written into it), signs them, records build provenance and opens a **draft** release; check its notes and publish it, and codeys out there see it within a day. Running the workflow by hand only builds, and keeps the files as an artifact. `CODEY_TEST_RELEASE=<folder> cargo test -- --ignored` installs a tarball signed with the test key in `src/update.rs` into a scratch folder, to test the updater end to end.

Working on the GNOME extension: `gnome-extension/tools/deploy.sh` hot-reloads changes to its `src/` without a logout. Changes to `extension.js` or `metadata.json` still need a login. Test in a nested shell with `dbus-run-session -- gnome-shell --devkit --wayland`.

## Demo scenes and recordings

`codey demo <scene.json> [--verbose]` plays a scripted session in a new tab, for recording demos. The tab runs the real Claude Code, so its screen, spinner, tool calls and timing are genuine, but the model behind it is a fake one inside the `codey demo` process: Claude Code is started with `ANTHROPIC_BASE_URL` pointing at it, and every reply comes from the scene. Tool calls in the scene really run (a `Read` reads the file, `mcp__codey__show` puts it on the stage), and nothing is sent to Anthropic. Demo tabs use their own Claude config folder (`~/.local/state/codey/demo/claude`, first-run dialogs answered, the scene's folder trusted), so demo sessions never appear in `~/.claude`, and they are never saved with the other tabs.

```json
{
  "cwd": "~/src/codey",
  "name": "codey",
  "title": "Code-link marker parsing",
  "steps": [
    { "prompt": "where does codey parse a code-link marker?",
      "turns": [
        { "think": 2, "blocks": [{ "text": "Let me look." }, { "tool": "Read", "input": { "file_path": "/abs/src/codelink.rs" } }] },
        { "blocks": [{ "text": "In `CodeRef::parse`:\n\n⟦codey:src/codelink.rs:22-35 \"here\"⟧" }] }
      ],
      "suggest": "show me where the card is drawn" },
    { "wait": 2 },
    { "run": "codey open src/codelink.rs:22-35 --note here" }
  ]
}
```

- **Scene:** `cwd` (relative to the scene file, `~` allowed), `name` (tab title), `title` (the session title the fake model returns), `mode` (a `--permission-mode`; default auto mode as in normal tabs), `allow` (tools allowed without asking, on top of `mcp__codey`, Read, Grep, Glob, Bash, Edit and Write), `args` (more `claude` arguments), `settle` (seconds to wait after Claude Code starts, default 1).
- **`prompt`** types the text at a typist's pace (`typing`: ms per character, default 45), presses Enter and waits for the turn to end. Its `turns` are the model's replies in order: each request of the agent loop takes the next one (a tool call's result comes back as the next request). A turn has `blocks` (`{"text": …}` or `{"tool": name, "input": {…}}`), `think` (seconds of spinner before it starts, default 1) and `speed` (characters per second while streaming, default 250). `suggest` is the prompt suggestion Claude Code shows afterwards (none by default).
- **Size:** `"size": [1440, 810]` sets the window's size (in logical pixels; unmaximized first), so takes come out the same.
- **Zoom:** `"zoom": 2.0` sets codey's terminal zoom for the scene and puts the previous zoom back at the end. Big text reads better in a video, and below 110 columns Claude Code doesn't open its own diff panel after edits.
- **Monitor:** `"monitor": "builtin"` (the laptop's own screen) or a connector name such as `"DP-5"` makes the window fullscreen on that monitor for the scene and leaves fullscreen at the end, so the recording is the monitor's resolution. Wayland doesn't let an application move its window to another monitor (GNOME ignores the monitor in a fullscreen request), so move the window there yourself first; the scene stops with a message if the fullscreen window doesn't come out at that monitor's size.
- **Panel zoom:** `"panel_zoom": 1.5` zooms the stage and files pages of the scene's tabs, to go with a zoomed terminal.
- **Points in an element:** a panel target can add `"at": [0.1, 0.05]`, a point inside the element as fractions of its width and height (default the centre), so a drag can go from one such point to another whatever the zoom.
- **Skip if present:** `"unless": {"panel": "stage", "selector": ".cmp"}` skips the step when the page already has that element.
- **Alone:** `"alone": true` closes, once the scene's tabs are up, every other tab whose session was never used (a fresh codey's own first tab) and the demo tabs left by earlier scenes; tabs with a session are never touched.
- **Several tabs:** `"tabs": [{"name": "docs", "cwd": "…", "title": "…"}, …]` opens more demo tabs before the scene's own one (which comes last and is in front). Each tab's Claude has its own queue of replies; a step with `"tab": "docs"` acts on that tab (default: the scene's own). A `prompt` with `"wait": false` returns once the prompt is submitted, so a tab can work in the background while the scene goes on elsewhere. The fake model lives in the `codey demo` process: a turn still running when the scene ends fails with an API error.
- **Pointer:** `{"move": target, "ms": 700}` glides codey's own pointer (drawn over the window, so recordings show it) to a target; `{"click": target}` glides there, shows a press and a ring, and clicks what is under it through the same code a mouse click reaches (a DOM click in the stage or a panel, the card or link handler in the terminal, `clicked` on a button); `{"drag": target}` holds the button down where the pointer is and glides to the target (pages get pointer events, so it draws a Mark box or moves the compare slider); `{"cursor": "hide"}`. Targets: `{"panel": "files"|"stage", "selector": css, "text": t}` (the first match containing t), `{"term": "card"|"item"|"link"|"text", "text": t}` (a code card, a stage entry, an inline link or text on the screen), `{"button": t}` (a button by label or tooltip), `{"tab": title}` (a session's tab; clicking selects it), `{"dx": …, "dy": …}` (from where the pointer is), `{"x": …, "y": …}` (window coordinates). `{"input": text, "panel": "files", "selector": "#filter"}` types into a field of a page.
- **Recording:** `"record": "clip.mp4"` (and optionally `"fps"`, default 30) at the top of a scene records the tab's window for the whole scene; `{"record": "clip.mp4"}` and `{"record": "stop"}` steps record part of it. GNOME's screen-cast portal captures the window and GStreamer encodes it in a process of its own, so recording doesn't slow codey down; the demo pointer is in the video, the real mouse isn't. The first recording asks which window to share; the portal's restore token is kept in `$XDG_STATE_HOME/codey/demo/screencast-token`, so later ones start without asking (delete it to choose again). GNOME streams a window inside a monitor-sized frame, so after stopping, ffmpeg finds the window in it and crops to it. Needs `gst-launch-1.0` with the PipeWire plugin and x264, and `ffmpeg`.
- **Narrator:** `{"say": "line"}` has a narrator say the line, captioned at the bottom of the window phrase by phrase in time with the voice, and waits until it's said (plus `"pause"`, default 0.4 s); with `"wait": false` the scene goes on while it's said. A line said while another is still playing starts when that one ends (and `--verbose` says how long it waited), so lines never overlap. The scene's `"voice"` (a Gemini TTS voice, default `Puck`) and `"style"` (how to say it) pick the voice. Before the scene starts, every line is voiced by fal's Gemini TTS and word-timed by fal's Whisper (key in `~/.config/fal/key`, sent through `curl`), and cached in `$XDG_STATE_HOME/codey/demo/voice/` by voice, style and text, so only new or changed lines cost anything. When recording, the voice is mixed into the video after stopping, each line where it was said. fal's content checker sometimes refuses a harmless line together with a style; rewording it a little helps. Gemini sometimes reads the style aloud before the line; when the transcript has clearly more words than the line, it's voiced again (up to four times).
- **Replies without a prompt:** `{"queue": [turns]}` adds replies for the next requests without typing anything (for a turn started by a stage note, say); `{"until": "busy"}` and `{"until": "idle"}` wait for the tab's Claude to start or end a turn (after a `prompt` with `"wait": false` whose turn needs clicks, like an `ask`).
- **Conditions:** `"unless_open": "stage"` (or `files`, `terminal`) on a step skips it when that panel is showing, for a click on a panel button that should only ever open it (a timed pop-up may or may not still be open). `"if_open": "stage"` is the reverse, for a click that should only ever close it.
- **Other steps:** `{"wait": s}`, `{"type": text}` (type without Enter), `{"keys": raw}` (raw input, e.g. `"\r"` or `"\u001b"`), `{"action": name}` (a window action such as `toggle-files`), `{"js": expr, "panel": "files"}` (evaluate in the stage or a panel page), `{"run": shell, "background": bool}` (in the scene's folder, with `CODEY_TAB` set to the demo tab, so `codey show`/`codey open`/`codey ask` act on it).

The demo video itself is made with these: `demo/` has its scene generator (`video.py`), the example project it uses (`breeze`), a script to reset the demo folders before a take (`prep.sh`) and one to add the title card and music (`finish.sh`); `demo/script.md` is the script.
