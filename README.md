# OpenBoard for Linux (and Windows)

**Plan. Organize. Execute.** A small, native project manager for one person, now on Linux, with room
for your AI agents.

This is a Linux port of [OpenBoard](https://github.com/igorsyrbu/openboard) by igorsyrbu (MIT). The Mac
app is a SwiftUI interface over a Rust core. This port keeps that Rust core as it is and replaces the
interface with a native Rust one built with [Slint](https://slint.dev). No web views, no Electron.

No accounts, no cloud. Your data stays in one SQLite file. You can export it as JSON at any time, and it
opens in the Mac app too. If you want the same data on your phone and other computers, run your own
OpenBoard server (on a NAS, for example) and point the app at it in Settings › Sync.

| | Linux (this port) | Mac app |
| --- | --- | --- |
| CPU when idle | ~0.03% | 0.03% |
| Memory when idle | ~30 MB | 45 MB |

Measured with sample data (5 projects, 56 work items), a minute after launch with the window open.

## Install

Requirements: Rust (`rustup default stable`) and the usual X11/Wayland libraries (`libxkbcommon`,
`libfontconfig`). On Debian or Ubuntu:

```bash
sudo apt install build-essential libfontconfig1-dev libxkbcommon-x11-0
```

```bash
./install.sh
```

This builds the app and installs `openboard-app` and the `openboard` agent command to
`~/.local/bin`, plus a launcher entry. `./install.sh --uninstall` removes them; your data stays.

To run without installing: `cargo run --release -p openboard`.

### Flatpak

Every push builds a Flatpak bundle in GitHub Actions (the **Flatpak** workflow). Download
`OpenBoard.flatpak` from a run's artifacts, then:

```bash
flatpak install --user OpenBoard.flatpak
```

```bash
flatpak run io.github.bolaji927.OpenBoard
```

Or build it yourself with `flatpak-builder` (it needs the Flathub remote for the runtime):

```bash
flatpak-builder --user --install-deps-from=flathub --install --force-clean \
    build-dir packaging/flatpak/io.github.bolaji927.OpenBoard.yml
```

The Flatpak keeps its data in the same place as a normal install, `~/.local/share/OpenBoard`, so the
app and an `openboard` command outside the sandbox see the same data. The agent command ships inside
too: `flatpak run --command=openboard io.github.bolaji927.OpenBoard mcp`.

The build runs offline from `packaging/flatpak/cargo-sources.json`, the list of every crate in
`Cargo.lock`. After changing dependencies, run `python3 packaging/flatpak/cargo-sources.py`; CI
fails if the list is out of date.

### Windows (portable, no installer)

Every push builds a portable Windows version in GitHub Actions (the **Windows** workflow). Download
`OpenBoard-Windows-portable` from a run's artifacts, unzip it anywhere you can write to (Documents, a
USB stick), and run `OpenBoard.exe`. It needs no installer and no administrator rights.

The app keeps everything (data file, settings, backups, the offline copy of a server's data) in the
`OpenBoard Data` folder next to `OpenBoard.exe`, and nothing in the registry. Without that folder it uses
`%APPDATA%\OpenBoard`. The exe isn't signed, so SmartScreen asks once: **More info › Run anyway**. Sync
works as on Linux (Settings › Sync), provided the computer can reach the server: for a server on your
tailnet, that means Tailscale running on it.

Behind a company proxy, the app uses Windows' own proxy settings, as a browser does: a manual proxy and
its bypass list, a setup script (PAC), or automatic detection (WPAD). Tailnet and home-network
addresses are tried directly first, everything else through the proxy first, and the app keeps
whichever reaches the server, switching again when the network changes. `HTTPS_PROXY` and `NO_PROXY`
override this on any system. Proxies that sign in with your Windows account (NTLM or Kerberos) aren't
supported; one that takes a user name and password works as `HTTPS_PROXY=http://user:password@proxy:8080`.

To build it yourself on Windows: `cargo build --release -p openboard` (Rust with the MSVC toolchain).
The window app is `target\release\openboard-app.exe`; create an `OpenBoard Data` folder next to it to
make it portable.

### Server and web app (TrueNAS, Tailscale, phone)

`openboard-server` (in `server/`) serves the same data to a browser: a web app with the desktop layout
on a laptop and a phone layout on an iPhone (add it to the Home Screen and it opens full-screen). Every
open page updates within a second when anything changes, from any device or from the `openboard`
command. It's one 5.6 MB binary with the web app, fonts and icons built in, and a 50 MB container
image, `ghcr.io/bolaji927/openboard-server`, built by the **Server image** workflow.

```bash
cargo run --release -p openboard-server            # then open http://localhost:7420
```

```bash
docker run -p 7420:7420 -v openboard-data:/data -e OPENBOARD_TOKEN=some-long-password ghcr.io/bolaji927/openboard-server
```

[packaging/truenas](packaging/truenas/README.md) has a ready-made TrueNAS app with a Tailscale sidecar,
so the server is reachable only on your tailnet, at `https://openboard.<tailnet>.ts.net`, or, with
`install.sh --public` (Tailscale Funnel), from any browser, behind your login.

| Setting | Default | |
| --- | --- | --- |
| `OPENBOARD_STORE` | `/data/OpenBoard.sqlite` in the image | the data file |
| `OPENBOARD_LISTEN` | `0.0.0.0:7420` | address and port |
| `OPENBOARD_TOKEN` | none | the access token: creates your login (user name and password) on the first visit, resets a forgotten password, and works as `Authorization: Bearer` for apps |
| `OPENBOARD_PUBLIC` | off | `1` when the server is on the public internet: it won't start without a token or login |
| `OPENBOARD_BACKUPS` | on | `0` turns off the daily JSON backup in `Backups/` next to the data file |

The web app is plain HTML, CSS and JavaScript in `server/web/` (no build step); its colors and sizes are
the variables at the top of `app.css`, matching `app/ui/theme.slint`. The API is `GET /api/state`,
`POST /api/call` with `{"op": …}`, `GET /api/events` (server-sent events) and `GET /api/export`; see
`server/src/api.rs`.

### Signing in

With `OPENBOARD_TOKEN` set, the first visit asks for it once to create your login: a user name and a
password of 10 characters or more (stored as an Argon2 hash in `auth.json` next to the data file).
After that, browsers sign in with the password and stay signed in for 30 days from their last visit.
**Settings › Security…** in the web app changes the password, turns on two-step sign-in (a code from
an authenticator app, scanned from a QR code), lists the signed-in browsers to sign out one or all,
and makes **app tokens** for the desktop app, scripts and agents, each revocable on its own. App
tokens can use your work items but can't change the login. Five wrong tries from one address lock it
out for 15 minutes. Forgot the password? **Forgot your password?** on the sign-in page sets a new one
with the access token, and signs out every browser.

### Accounts for co-workers

The first login is the admin's. **Settings › Security… › Accounts** invites co-workers: name them,
send the link, and they choose their own user name and password. Each account is its own OpenBoard
on the same server, with its own projects and work items, two-step sign-in, app tokens (for their
desktop app and agents), share links, phone reminders and daily backups; nobody sees anyone else's
work. An invite link works once, for 7 days. **Reset link** sends someone a link to choose a new
password (it signs out their browsers and turns two-step sign-in off), and **Turn off** locks an
account out (sign-in, tokens, share links, reminders) while keeping its data until **Turn on**.

Everything stays in the data folder: the admin's files where they always were, and each co-worker's
in `accounts/<id>/` (data file, `auth.json`, `shares.json`, `Backups/`), listed in `members.json`.
Moving the server to another machine (a VPS, say) is copying that folder.

### Claude on claude.ai (custom connector)

The server signs apps in with OAuth, so Claude's chat can use your OpenBoard: in claude.ai, **Settings
› Connectors › Add custom connector**, give it `https://<your server>/api/mcp` (it must be reachable
from the internet: Tailscale Funnel with `OPENBOARD_PUBLIC=1`), and connect. A page on your server asks
you to sign in (each person into their own account, with their two-step code) and to allow Claude.
After that Claude has the same tools as `openboard mcp`. **Settings › Security… › Connected apps**
lists what you connected and disconnects it. Access tokens last an hour and refresh for 90 days from
the last use; the server keeps only their hashes.

### Templates

Save a board to start new projects from, or a module with its work items to reuse on any board:

- **Board template**: **Save board as template** in a project's menu keeps its lanes, labels, modules
  and their work items, the other work items, and its look. **New project** then offers **Start from**
  with your board templates.
- **Module template**: the template button on a module (Modules page), or **Save as template…** in its
  menu in the web app. **From template** on any board's Modules page adds it there, with its work items
  and the labels they use (lanes and labels match by name; a board template adds all its modules).

Templates start work fresh: in progress and done items go to To Do, and due dates aren't kept. They're
listed in the web app under **Templates** (⌘K, or the Projects list) and in the desktop app under
**Settings › Data**, to rename or delete; they travel in full exports. Agents use `list_templates`,
`save_template`, `create_project_from_template` and `add_template_to_project`, and the command
`openboard templates`, `save-template`, `new-project` and `use-template`.

### Markdown export

**Export Markdown** in a project's menu (Ctrl Alt M, or ⌘K in the web app) writes the board as a
Markdown file: the project's name, then each module as a heading with its work items in board order,
then the work items in no module. The preview updates as you choose:

- **Layout**: **Sections** (a heading per work item, its details, then its notes), **Checklist** (one
  `- [ ]` line each, ticked when done), **Table** (a table per module), or **Work plan**: task cards
  three to a row under each module's heading, with a priority stripe, lane, chips and a line of notes
  (HTML, which Obsidian, GitHub and most Markdown viewers show as cards).
- **Group by** module, lane, module then lane, or nothing; **sort** in board order, by priority, or
  by due date. Module headings show "3 of 8 done".
- **Due**: any time, this week, next week, this month, the next 30 days, overdue, or a custom range.
  Work items due **TBD** and those with no date can be kept or left out.
- **Modules** to include, and the **most per group** (3, 5, 10, 20, or all).
- What each work item shows (id, lane, priority, type, labels, due date, notes, created and completed
  days) and what else goes in (a summary line, progress, the board's notes, module descriptions,
  done and archived items, done items struck out, overdue marked, front matter for Obsidian).
- **Presets**: Full board, Work plan, Due this week and Checklist, plus your own (**Save preset**).

**Save .md…** (desktop) or **Download .md** (web) writes the file, and **Copy** puts it on the
clipboard. Your choices are kept for next time. Agents use `export_markdown`, and the command
`openboard markdown WEB --preset "Work plan" --range next_30_days --out plan.md`.

Due dates can also be **TBD**: a date still to be decided. Pick TBD next to the date in a work item's
panel; it shows on cards and can be filtered in or out of a Markdown export.

### Read-only share links

**Share read-only link…** in a project's menu (or ⌘K) makes a link to that one board for someone
without a login. It shows the lanes, the names of the work items, and how many are done, and updates
live as you work. Tick what else it may show (ids, type, priority, labels, module, due date); notes,
history, archived items and your other projects never leave the server, which trims the board before
sending it. A link can expire after a day, a week, 30 or 90 days, and **Turn off** stops it at once.
Links are kept in `shares.json` next to the data file, not in exports. On a private tailnet only people
on it can open them; with public access (Funnel), anyone with the link can.

### Today, reminders, and the weekly review

**Today** (Ctrl T, or T in the web app) is where you pick what you'll work on: add items from a search,
from what's due or overdue, or from what was left open last time. Check them off as you go, move one to
tomorrow, or move everything still open at the end of the day. Ctrl D (D in the web app), or the sun
button in the task panel, puts the selected item on today's plan.

Reminders ask about the plan: at **8** what's due and planned ("Plan your day"), at **12** a check-in,
at **3** what's left before the end of the day, and at **5** a wrap-up, Monday to Friday; on **Friday at
4** the **weekly review**: what got done, what slipped, what's overdue and due next week, and how the
planned days went, ready to copy as Markdown. Change the times, the review day, and weekends in
**Settings › Reminders**.

- **On the desktop**, the app shows a notification and opens the check-in in the window, where you can
  check items off or change the day. If you open it later in the day, the morning check-in shows then.
- **On your phone**, the server sends them through [ntfy](https://ntfy.sh), even when your computer is
  off: install the ntfy app, turn on **Phone notifications** in Settings › Reminders (the app or the web
  app, while connected to the server), and subscribe to the topic it shows. A tap opens Today or the
  review in the web app. Use **Send a test** to check. Topics on ntfy.sh are public to anyone who knows
  the name, so keep the long random one, or point it at your own ntfy server with an access token.

Agents can plan the day and write the review too: `get_today`, `plan_today`, and `weekly_review`.

### Calendar and time tracking

**Calendar** (Ctrl L, or L in the web app) shows a month of due dates for every project, colored by
project; each project has its own under its name in the sidebar. Drag a card to another day to change
its due date, or onto the **TBD** and **No due date** lists beside the month. Done items show struck
through, unless you turn them off.

Each work item can have an **estimate** (`4h`, `1h 30m`, `90m`, `1:30`) and a **time log**. Start the
timer in the task panel, or with Ctrl . (`.` in the web app); only one runs at a time, so starting
another stops it, and the running one shows in the sidebar wherever you are. A timer that has run four
hours asks whether you're still on it (on your phone too, with phone notifications on). Log time you
spent by hand with a length and a day; an earlier day's time starts at 9:00. Cards show the time
spent, against the estimate when there is one; the weekly review adds a section on where the week's
time went.

Each project's **Time** page is its timesheet: this week, last week, this month, last month, all, or
any two days, grouped by work item or by module, with each entry's start and end times. Copy it, or
save it as Markdown or CSV for a spreadsheet or an invoice.

**Export** on the calendar saves one to six months:

- **PDF or PNG**: a printable page per month, landscape or portrait, A4 or Letter, with a legend of
  project colors and the TBD items underneath. The web app opens the browser's print dialog; choose
  Save as PDF.
- **Markdown grid**: a table per month that reads as a calendar in Obsidian.
- **Agenda**: Markdown checklists by week and day.

Agents can see the calendar, run timers, log time, and write timesheets and calendars too:
`get_calendar`, `start_timer`, `stop_timer`, `log_time`, `list_time`, `export_timesheet`, and
`export_calendar`.

### Syncing the desktop app

In **Settings › Sync**, enter the server's address (`https://openboard.<tailnet>.ts.net`, or
`192.168.1.20:7420` on your network) and an app token (or the access token), then **Connect**. The app then works on the
server's data: changes made on your phone, in the web app, on another computer, or by an agent show in
the window within a second, and yours show there. **Copy** (in the same tab) merges this computer's
local projects into the server once, to move in.

If the server can't be reached, the app opens with the last copy of its data (kept in
`~/.cache/OpenBoard/server-copy.json`) and shows **Offline**, and it reconnects by itself. You can keep
working: new work items, edits, labels, moves, archiving, and planning show at once and wait (in
`~/.cache/OpenBoard/outbox.json`, so a restart keeps them; the badge counts them). When the server is
back they're sent in order. If the same field was changed elsewhere meanwhile, say on your phone, the
app shows both versions and you pick which stays. Projects, lanes, labels, and modules still need the
server. **Disconnect** goes back to the local data file, which is left as it was. The address and
token are kept in the settings file, readable by you only. Backups and exports, while connected, are of
the server's data.

The `openboard` command on your computer still works on the local file; agents that should see the
server's data run it on the server (see [packaging/truenas](packaging/truenas/README.md)).

Moving from the Mac? Export from the Mac app (File › Export), then
`openboard-app --import OpenBoard.json`, or use Import in Settings › Data.

## Features

- **Kanban or List.** Backlog as the first column, your own lanes after it. Drag a card and the lane
  makes room. Ctrl ] and Ctrl [ move the selected card a lane; Ctrl Enter marks it done.
- **Work items** with ids like `WEB-12`, four types, five priorities, colored labels, due dates,
  modules, and notes. Double-click a title to rename it in place (Ctrl Shift R).
- **Task panel** beside the board, with Details and **History**: every change to a work item, what it
  was and what it became, with the time.
- **Notes in Markdown**, shown formatted in the task panel: headings, bold, italic, links, lists,
  quotes, code, and `- [ ]` checklists you tick with a click. Click the text or the pencil to edit.
- **Add to calendar.** Save one work item as an `.ics` event for your work calendar (Outlook, Google,
  Apple): all day on its due date, or at a time for its estimate, with a reminder if you like, and the
  notes and a link back in the event. The calendar button in the task panel, Ctrl Shift C, or Ctrl K
  (in the web app, Shift C or the item's ⋯ menu; on a phone, Save opens the share sheet). Agents use
  `export_event`, the command `openboard event WEB-12`. Adding an item again updates its event.
- **Projects as spaces.** The sidebar shows one project at a time: Overview, Work items, Modules,
  Labels, Calendar, Time, Archive, then pins and folding sections. Ctrl 1–9 or Ctrl Alt ←/→ switch projects, and the
  window takes the new project's colors.
- **A theme per project**: up to three colors, a light, dark or system sidebar, intensity, and grain,
  with an icon or any emoji (Ctrl Shift T).
- **Home** (Ctrl 0): what's overdue, due this week, and in progress across every project.
- **Today** (Ctrl T): plan the day, with check-ins through it and a weekly review on Friday, as desktop
  notifications and phone pushes.
- **Calendar** (Ctrl L): due dates by month, per project or across all of them; drag a card to a day.
  Export a month as a printable PDF or PNG, a Markdown grid, or an agenda.
- **Time tracking**: a timer (Ctrl .), a time log, and estimates, with totals on cards and in the task
  panel, and a timesheet per project as Markdown or CSV.
- **Undo** (Ctrl Z, Ctrl Shift Z to redo) for changes to work items and the day's plan, in the app and
  the web app.
- **Ctrl K** searches every project (titles, ids, notes, labels, modules) and runs commands.
- **Archive** work items: off the board and out of search, history kept, back in a click.
- **Your data**: export everything (Ctrl Shift E) or one project (Ctrl Alt E) as JSON, import merged
  or replacing (Ctrl Shift I), and a daily JSON backup (the last 14 are kept). Export a board as
  **Markdown** (Ctrl Alt M), grouped by module, with the details you tick.
- **Settings** (Ctrl ,): light, dark, or system; accent color; card density and what cards show;
  page frame; glass or solid cards; **Sync** with your own OpenBoard server.
- **Agents**: the `openboard` command and its MCP server let Claude, Codex, or any agent list, add,
  edit, move, and archive work items. The app shows each change within a second. See
  [AGENTS.md](AGENTS.md).

## Agents

```bash
openboard help                                  # the guide, for people and agents
openboard add WEB "Fix the footer links" --label Bug
openboard add-module WEB "Launch"
claude mcp add openboard -- openboard mcp       # or any MCP client
```

Agents list, add, edit, move and archive work items and create modules, by the names you see
(`WEB-12`, "In Progress", "Launch"). Labels stay yours to make.

With a server, connect Claude to it instead, so its changes land on the data your phone and other
computers share, from any computer on your tailnet:

```bash
claude mcp add --transport http openboard https://openboard.<tailnet>.ts.net/api/mcp \
    --header "Authorization: Bearer <an app token>"
```

Then ask, for example, "add a Holiday sale module to WEB with three tasks for the banner, the email
and the landing page". Claude on claude.ai and the phone apps connect to MCP servers from Anthropic's
cloud, which can't reach a private tailnet; Claude Code and other MCP clients on your own computers can.

## How it's built

```text
Slint UI (app/ui/*.slint)        what you see: theme, sidebar, board, panel, sheets
   |  app/src: state.rs turns store data into UI models and runs every action;
   |           backend.rs is the local file or an OpenBoard server, behind the same calls
Rust core (core/)                models, rules, SQLite, search, export/import, the agent command
   |  server/: the core over HTTP, with live updates and the web app (server/web) built in
```

- **`core/`** is the OpenBoard core from the Mac app, unchanged except for `cli::default_store_path`,
  which picks the data folder per platform.
- **`app/ui/theme.slint`** holds every color, size and font, so restyling the app means editing that
  file. Widgets such as text fields and switches use Slint's Cupertino (macOS-style) look.
- **Rendering** uses Slint's software renderer by default: it redraws only what changed and needs no
  GPU driver, which keeps memory low. To render on the GPU with OpenGL, run with
  `SLINT_BACKEND=winit-femtovg`.
- **Font**: JetBrains Mono (SIL Open Font License, `app/fonts/OFL.txt`), embedded in the binary.
- **Icons**: [Lucide](https://lucide.dev) (ISC, `app/icons/LICENSE-lucide.txt`). Projects store the Mac
  app's SF Symbol names, so icons carry over between the two apps. `app/icons/project-map.txt`
  maps each one to a Lucide icon.

Data lives in `$XDG_DATA_HOME/OpenBoard/OpenBoard.sqlite` (also under Flatpak; usually
`~/.local/share/OpenBoard/OpenBoard.sqlite`); settings in `~/.config/OpenBoard/settings.json`.
Set `OPENBOARD_STORE` to use another data file.

## Shortcuts

The Mac app's ⌘ shortcuts use Ctrl here. These are the defaults: Settings › Shortcuts lists them all and
changes them (click one, press the new keys; Backspace leaves an action without one), with a button to
restore the defaults. The web app has the same list under Settings › Keyboard shortcuts, kept per browser.

| Action | Keys |
| --- | --- |
| Search and commands | Ctrl K |
| New work item | Ctrl N |
| Home | Ctrl 0 |
| Today | Ctrl T |
| Selected item on today's plan | Ctrl D |
| Calendar (all projects) | Ctrl L |
| Start or stop the timer on the selected item | Ctrl . |
| Undo / redo | Ctrl Z / Ctrl Shift Z |
| Project 1–9 | Ctrl 1–9 |
| Next / previous project | Ctrl Alt → / ← |
| Move card a lane right / left | Ctrl ] / Ctrl [ |
| Mark done | Ctrl Enter |
| Rename selected work item | Ctrl Shift R |
| Edit project theme | Ctrl Shift T |
| Hide or show the sidebar | Ctrl S or Ctrl \ |
| Page frame on or off | Ctrl Alt F |
| Export all / project | Ctrl Shift E / Ctrl Alt E |
| Export project as Markdown | Ctrl Alt M |
| Import | Ctrl Shift I |
| Settings | Ctrl , |
| Close panel, cancel | Esc |

## Not ported (yet)

- The two-finger swipe between projects (keyboard shortcuts do the same).
- Changing the app icon from Settings: Linux launchers read the icon from the installed desktop entry.
- Liquid Glass: cards and sheets are drawn translucent by the app itself instead.

## License

[MIT](LICENSE), as the original. JetBrains Mono is under the SIL Open Font License 1.1; Lucide icons
under the ISC License.
