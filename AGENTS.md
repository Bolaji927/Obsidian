# Working with OpenBoard tasks

OpenBoard is a local project manager. You can read and change its work items with the `openboard`
command, or with its MCP server (`openboard mcp`). Both use the same rules as the app, every change
shows in the app within a second, and each edit is kept in the task's History.

## Names

- Projects have a key: `WEB`. Use it wherever a project is asked for (the name works too).
- Tasks have an id: `WEB-12` (project key, dash, number). Ids never change.
- Status is a lane. Use the lane name ("In Progress", "Review") or a status word:
  `backlog`, `todo`, `doing`, `done`. A project may have several lanes of one status.
- Labels and modules are named per project. Unknown names are refused with the list of real ones;
  run `openboard projects` to see them. Agents can create modules (`create_module`), not labels.
- Priority: `none`, `low`, `medium`, `high`, `urgent`. Type: `task`, `bug`, `feature`, `improvement`.
- Due dates are `YYYY-MM-DD`, or `TBD` for a date still to be decided (it isn't "no date": exports
  can keep or leave out TBD items). `--no-due` clears it.

## Command

Every command prints JSON. Errors go to stderr with exit code 1 and say what to fix.

```
openboard projects                                  projects, keys, lanes, labels, modules
openboard tasks WEB [--status doing] [--label Bug] [--module Launch] [--all] [--archived]
                                                    open work items in board order (--all adds done,
                                                    --archived lists the archived ones instead)
openboard show WEB-12                               one item with notes and change history
openboard search "header bug" [--limit 20]          search every project
openboard add WEB "Title" [--notes …] [--status todo] [--priority high] [--type bug]
              [--due 2026-12-01] [--estimate 4h] [--label Bug] [--label Design] [--module Launch] [--top]
openboard edit WEB-12 [--title …] [--notes …] [--append-notes …] [--status doing]
              [--priority …] [--type …] [--due 2026-12-01 | --no-due] [--estimate 2h | --estimate ""]
              [--label …]… [--add-label …] [--remove-label …] [--module … | --no-module]
openboard move WEB-12 "In Progress"                 same as edit --status
openboard done WEB-12                               move to the Done lane
openboard add-module WEB "Launch" [--description …]  a new module, to group work items in
openboard templates                                 saved board and module templates
openboard save-template WEB [--module Launch] [--name …] [--description …]
                                                    save the board (or one module) as a template
openboard new-project "Site" "My Blog" [--key BLG]  a new project from a board template
openboard use-template "Launch" WEB                 add a module template to a board
openboard markdown WEB [--preset NAME] [--layout sections|checklist|table|work_plan] [--group-by …]
              [--sort board|priority|due] [--details id,lane,notes,…] [--module NAME]… [--from DAY]
              [--to DAY] [--range this_week|…] [--no-tbd] [--no-undated] [--max N] [--no-done]
              [--archived] [--front-matter] [--out FILE]
                                                    the board as Markdown, grouped by module
openboard today [DAY]                               the day's plan: planned items, due, overdue,
                                                    and what's still open from the last planned day
openboard plan WEB-12 WEB-14 [--day DAY] [--remove] add items to a day's plan (today by default)
openboard plan --move-open-to DAY [--day DAY]       move the plan's open items to another day
openboard review [DAY]                              the weekly review of the week holding DAY
openboard calendar [WEB] [2026-12] [--all]          a month of due dates (every project without WEB),
                                                    with the TBD and undated items
openboard calendar-export [WEB…] [--month 2026-12] [--months N] [--format page|grid|agenda]
              [--show id,project,priority,time] [--no-done] [--no-tbd] [--undated] [--empty-days]
              [--front-matter] [--portrait] [--letter] [--out FILE]
                                                    the month to print (SVG pages) or keep (Markdown)
openboard event WEB-12 [--day DAY] [--start 14:00] [--minutes 1h] [--reminder none|start|hour|day]
              [--no-id] [--link URL] [--out FILE.ics]
                                                    one work item as a calendar event (.ics)
openboard start WEB-12 [--note …]                   start the timer (the running one stops)
openboard stop [--note …]                           stop the timer
openboard log WEB-12 1h30m [--day DAY] [--start 09:00] [--end 10:30] [--note …] [--utc-offset -05:00]
                                                    log time spent by hand
openboard time WEB-12|WEB [--from DAY] [--to DAY] [--range this_week|…]
                                                    the time logged, entry by entry, with totals
openboard timesheet WEB [--from DAY] [--to DAY] [--range this_week|last_week|this_month|…]
              [--group-by task|module] [--format markdown|csv] [--module NAME]… [--out FILE]
openboard archive WEB-12                            hide it from the board; kept, with its history
openboard restore WEB-12                            bring an archived item back to its lane
openboard delete WEB-12 --yes                       delete for good (no undo); prefer archive
openboard mcp                                       run as an MCP server on stdin and stdout
```

Notes are Markdown (headings, lists, `- [ ]` checklists, quotes, code, bold, italic, links); the app shows them formatted.

`--label` repeats; on `edit` it replaces all labels, while `--add-label` and `--remove-label`
change some. `--append-notes` adds a paragraph to the notes; prefer it to rewriting `--notes`.

## MCP

Add it to Claude Code with `claude mcp add openboard -- openboard mcp`. Tools: `list_projects`,
`list_tasks`, `get_task`, `search_tasks`, `create_task`, `update_task`, `create_module`,
`list_templates`, `save_template`, `create_project_from_template`, `add_template_to_project`,
`export_markdown`, `get_today`, `plan_today`, `weekly_review`, `get_calendar`, `start_timer`,
`stop_timer`, `log_time`, `list_time`, `export_timesheet`, `export_calendar`, `export_event`, `archive_task`,
`restore_task`.

An OpenBoard server (`openboard-server`) serves the same tools over HTTP at `/api/mcp`, on the data
every synced device shares: `claude mcp add --transport http openboard https://<server>/api/mcp
--header "Authorization: Bearer <token>"`. A server can hold co-workers' accounts too: an app token
works on its own account's data only. Claude on claude.ai connects with OAuth instead: add
`https://<server>/api/mcp` as a custom connector and sign in when asked. They take the same fields as the command, in snake_case (`append_notes`,
`add_labels`, `include_done`, `archived`). There is no delete tool: archive instead, which the user
can undo in the app.

## Today and the weekly review

A day's plan is the work items someone means to work on that day, in order. `get_today` (the command's
`today`) shows it with what's due that day, what's overdue, and what was planned on the last earlier
day and is still open; `plan_today` adds (`add`), takes off (`remove`), or moves the open ones to
another day (`move_open_to`). Days are `YYYY-MM-DD`; left out, it's today in UTC. Plan what the person
asks for; don't fill their day on your own. Reminders through the day (desktop notifications, and
phone pushes from the server) ask about the plan.

`weekly_review` sums up a week, Monday to Sunday: done, created, slipped (due that week, still open),
overdue, in progress, due next week, TBD, and how the planned days went, as Markdown. Asked to write
the review, start from it and add what stands out; keep the person's own words for their work items.

## Calendar and time

`get_calendar` (the command's `calendar`) is a month of due dates, Monday first, for one project or
every project, with the open work items due TBD or with no due date. To move an item to a day, change
its due date.

Each work item can have an estimate (`--estimate 4h`; `1h 30m`, `90m`, `1.5h`, and `1:30` all work)
and a time log. One timer runs at a time: `start_timer` stops the one that was running, and a long
timer gets a reminder. `log_time` adds time by hand: a duration (ending now, or from `start`), or a
start and an end on a day. Clock times are UTC unless `utc_offset` says otherwise, so pass the person's
offset when you know it. `list_time` shows the entries of a work item or a project; `get_task` shows
an item's estimate and total. Log only time the person spent or asked you to log.

`export_timesheet` (the command's `timesheet`) writes a project's time between two days, or over a
`range`, as Markdown or CSV: entries grouped by work item or by module, each with its day, start, end,
length, and note, with totals.

`export_calendar` (the command's `calendar-export`) writes one or more months of due dates: `page` is
an SVG page per month to print (landscape A4 unless `--portrait` or `--letter`; `--out cal.svg` writes
`cal-2026-12.svg` and so on), `grid` is Markdown with a table per month that reads as a calendar in
Obsidian, and `agenda` is Markdown checklists by week and day. `--show` picks what each item shows:
`id`, `project`, `priority`, `time`.

`export_event` (the command's `event`) writes one work item as an `.ics` calendar event, to add a major
item to a work calendar without syncing them all: all day on its due date unless `start` gives a time
(then `minutes` long, or its estimate, or an hour), on `day` for an item that's TBD or undated. The
title is "WEB-12 Title" (`include_id: false` leaves out the id), the notes go in the description, and a
`reminder` can ring at the start, an hour before, or a day before. The event keeps one id, so adding it
again updates it. Nothing in OpenBoard changes.

## Templates

A board template is a whole project to start from: its lanes, labels, modules and their work items,
the other work items, and its look. A module template is one module and its work items, to add to any
board. Templates start work fresh: work in progress or done goes to To Do, and due dates aren't kept.
Lanes and labels match by name on the board a module template is added to; missing labels are made.
Templates are named; use the name wherever a template is asked for.

## Markdown

`markdown` (MCP `export_markdown`) writes a board as Markdown: the project's name, then each module
as a heading with its work items in board order, then the work items in no module. `--details`
picks what each work item shows: `id`, `lane`, `priority`, `type`, `labels`, `due`, `notes`,
`created`, `completed`, plus `summary` (counts and date under the title), `board_notes`, and
`descriptions` (module descriptions), or `all`. Without it, all but `created` and `completed`.
`--no-done` leaves out Done lanes, `--archived` adds archived items, and `--out` writes the file.

- `--layout`: `sections` (a heading per work item), `checklist` (one `- [ ]` line each; `--checklist`
  is the same), `table` (a table per group), or `work_plan` (HTML task cards, three to a row, under
  each module's heading).
- `--group-by` `module` (default), `lane`, `module_lane`, or `none`; `--sort` `board` (default),
  `priority`, or `due`. Module headings show "3 of 8 done" unless `--no-progress`.
- `--module` repeats to keep only those modules (`"No module"` for work items in none).
- Due filters: `--from` and `--to` (`YYYY-MM-DD`), or `--range` `this_week`, `next_week`,
  `this_month`, `next_30_days`, or `overdue` (counted from today, UTC; weeks start Monday). With a
  filter, TBD and undated work items still show unless `--no-tbd` or `--no-undated`.
- `--max N` shows at most N work items per group, then "…and 4 more".
- `--front-matter` adds YAML properties for Obsidian; `--heading-level 2` starts the title at `##`.
- `--preset` starts from a saved set of choices: `Full board`, `Work plan`, `Due this week`,
  `Checklist`, or one saved in the app; the other flags change it.

## Good habits

- Read before you write: `show` the task, or `tasks` the lane, so you don't duplicate work.
- Keep titles short and put detail in notes. Add what you did with `append_notes`.
- Move a task to `doing` when you start it and to `done` when it's finished.
- The data is the user's own. To get rid of a duplicate or dropped item, archive it; delete only
  when the user asks.

## Where the data is

`~/Library/Application Support/OpenBoard/OpenBoard.sqlite`. Pass `--store <path>` or set
`OPENBOARD_STORE` to use another file, for example a copy in `/tmp` for trying things out.

<!-- The app's built-in guide (`openboard help`, the MCP server's instructions) ends above this line. -->

# Working on OpenBoard's code

For agents and people changing OpenBoard itself. A native macOS project manager for one person:
Rust core plus a SwiftUI app, local SQLite data, no server, no Xcode project.

## Layout

- `core/` Rust crate `openboard-core`: models, rules, SQLite (`rusqlite`, bundled), JSON export and import. All logic and validation live here.
  - `src/store.rs` the `ProjectStore` object exported to Swift; task edits record a `TaskChange` each (the task's history). `src/db.rs` schema migrations and queries. `src/transfer.rs` export and import. `src/markdown.rs` a board as Markdown, grouped by module, with the details picked (`MarkdownOptions`). `src/templates.rs` board and module templates (a `template` table, content as JSON; saved, used, exported in full exports). `src/search.rs` the ⌘K search: every word must match somewhere (title, notes, id, labels, module, cycle, project), ranked, any script. `src/time.rs` time entries (one running timer at a time), estimates, `parse_minutes`, and the timesheet (Markdown or CSV). `src/calendar.rs` a month of due dates. `src/calendar_export.rs` the calendar export: an SVG page per month to print, a Markdown grid, or an agenda (`CalendarExportOptions`); the desktop app draws the pages as PNG or PDF with resvg (`app/src/print.rs`), and the web app prints them.
  - `src/agent.rs` what agents use: tools (`list_projects`, `list_tasks`, `get_task`, `search_tasks`, `create_task`, `update_task`, `create_module`, `list_templates`, `save_template`, `create_project_from_template`, `add_template_to_project`, `export_markdown`, `get_today`, `plan_today`, `weekly_review`, `get_calendar`, `start_timer`, `stop_timer`, `log_time`, `list_time`, `export_timesheet`, `export_calendar`, `export_event`, `archive_task`, `restore_task`, plus `delete_task` for the command only: agents archive instead) that take names people see (`WEB-12`, lane names, label names), the MCP handler, and the command-line parser. `src/bin/openboard.rs` is the `openboard` command (`openboard mcp` serves MCP on stdio). The first part of `AGENTS.md` (above its marker line) is the guide built into the binary (`openboard help`, MCP `instructions`), so keep it in step with the tools.
- `Sources/OpenBoardCore/` and `Sources/OpenBoardCoreFFI/include/` are generated by `build.sh` (UniFFI). Never edit them; they are git-ignored.
- `Sources/OpenBoard/` the SwiftUI app. `AppModel.swift` holds state and calls the store (projects, labels, modules, and lanes in `AppModel+Projects.swift`; work items, export, and import in `AppModel+Tasks.swift`); views stay thin. The loaded arrays are written only in `AppModel.swift` (`reload`, the `replaceLocally` helpers), and `attempt` wraps every store call so a failure shows as `errorMessage`. `Entry.swift` is `@main`: the app, or the agent command when started as `openboard`.
  - Window (`ContentView.swift`): no title bar and no split view. The sidebar and the page sit side by side on one background (sidebar material plus the project theme); the page is a rounded card inset by the page frame (Settings > Appearance, ⌥⌘F), so sidebar and frame read as one surface. The sidebar resizes by its edge (210 to 320 pt) and hides with ⌘S (`model.isSidebarVisible`); hidden, it takes the traffic lights with it and peeks in from the left edge. The selected work item opens in `TaskPanel` (`TaskDetailView.swift`) on the right, on the same background, with Details and History tabs. Title and notes save after a 2 s pause, on Return, on leaving the field, or with the ✓ that shows while they're unsaved; everything else saves at once. The store folds a title or notes change into the previous one to the same field within a minute (`record_text`), so History shows one entry per edit. Replacing the `.sidebar` command group drops groups placed `before: .sidebar`, so the View menu items all live in one `CommandGroup(replacing: .sidebar)`.
  - Navigation: the sidebar (`SidebarView.swift`) works like Arc's Spaces: one project page at a time (its tabs Overview, Board, Modules, Labels, then pins, modules, and labels), project icons along the bottom. `SpacePager.swift` slides pages on a two-finger swipe (a local scroll-event monitor, since SwiftUI has no trackpad swipe) or icon click; pages trail the fingers on a short spring and give way past 45 %, release plays a set-length timing curve, the content switches near the end of a slide while the pages keep their own anchor until it ends (timers, not SwiftUI animation completions, which didn't fire reliably), and only the small pager views read the offset, so nothing heavy redraws mid-slide. `SpaceTheme.swift` holds each project's theme (up to three colors, Auto/Light/Dark sidebar, intensity, grain) and blends two themes by the pager's progress over sidebar and window. `ThemeEditor.swift` is the Arc-style editor popover; it previews live and saves on close. `NewProjectPage.swift` is the New Project form: a sidebar page after the last project (`SpacePager.draftID`, a "+" page on overscroll), backed by `model.projectDraft` and saved only by Create (`create_project_from`). `ProjectMenu.swift` is the one project menu everywhere (its items are data, `ProjectMenu.items`, so `AppKit/SidebarMenuFallback.swift` can show them as an AppKit menu when a right-click in the sidebar brings up no SwiftUI menu); `SpaceBar.swift` is the bottom bar: the project list on the left, the projects in the middle as dots like Arc's (four show, more scroll; the current one shows its icon), New Project on the right; `IconPicker.swift` is Arc's space icon picker (Emoji with search and categories, Icon with filled symbols, trash to clear); project icons never sit on a color tile; a project without an icon (the picker's trash) shows a folder on pages and a dot in the bottom bar; `ProjectList.swift` is the list of all projects (⌘P, the list button in the bottom bar); `ManageProjectsView.swift` reorders, archives, and restores. `Pins.swift`: pinned tasks, cycles, and modules, and `SidebarSection` (folding titles). `PaletteCommand` (`PaletteCommands.swift`) lists the commands ⌘K can run. Liquid Glass goes through `Theme.swift`: `liquidGlass(in:)` for surfaces (cards, the task panel's groups), `glassButton()` and `glassMenu()` for buttons and menus (`GlassCapsuleButtonStyle`, a capsule of glass sized by the control size; prominent tints it with the accent; bordered on macOS 15). Every button and menu we style is glass (except the bottom bar's two end icons, bare like Arc's): icon-only ones round (`glassButton(circle: true)`, `glassMenu(circle: true)`), text ones capsules; tabs are `GlassTabs`, dates `GlassDatePicker`, the ⌘K panel and Home/Overview/Modules/Labels cards glass. No `.borderless`/link-style buttons, materials, or segmented pickers in the app's own UI. Native controls (forms, toggles, sliders, Settings, alerts) already draw in the macOS 26 style. `tools/snap.sh` can't capture glass (and pages with glass menus come out without their header), so check glass on screen. Tab views live in `ProjectView.swift` and `PlanningViews.swift`. Cycles were removed from the app; Rust still stores and exports them so old data isn't lost. Work items show as Kanban (`BoardView`, backlog as the first column) or List. `TaskPanel` is the inspector, `NewTaskSheet` the create modal, `SearchPalette` the ⌘K search across all projects (projects, work items, modules) and command bar. Notes are Markdown, edited like Obsidian's Live Preview (`Markdown.swift`): `MarkdownEditor` is an AppKit text view (TextKit 1) where the line with the caret shows its Markdown and the other lines, or all of them once focus leaves, show formatted; `MarkdownStyler` sets the styles and marks characters to hide or draw as a bullet or box, and the layout manager delegate does the hiding. Headings, lists, checklists, quotes, fenced and inline code, rules, bold, italic, strikethrough, links; ⌘B and ⌘I wrap the selection. A fenced block (```` ```yaml ````) is one rounded panel drawn behind its lines (`drawBackground`), with a copy button, the language as its label, and colors from `SyntaxHighlighter` (keywords, strings, numbers, comments, keys, tags; per line, about 25 languages). The editor is as tall as its text (`sizeThatFits`). `MARKDOWN` lines and `notes-editing-*.png` check it. `NewTaskSheet` is the work item sheet (820 wide): it creates a new item (`TaskDraft`), or edits a selected one opened from the task panel's expand button or Task › Open… (⌘O) (`TaskDraft(editing:)`, saved by `AppModel.apply`). Return in the title creates or saves. Shared card parts and menus: `TaskParts.swift`; chips, type and priority icons, palette, and `FlowLayout`: `Theme.swift`.
  - Board dragging (`BoardDrag.swift`) is a plain `DragGesture`, not system drag and drop: the lifted card is a live overlay. On release the task moves at once (lanes reflow while the overlay glides, 0.17 s on a timing curve, not a spring, so it ends on time), the real card waits invisible in its slot, and it takes the overlay's place in the same frame. System drag and drop drops its image on mouse-up and the card reappears elsewhere, which reads as a jump. Lane items carry their own bottom gap instead of stack spacing, so a collapsed dragged card leaves no gap. `tools/snap.sh` logs `DROP` lines; every gap must be 0.
  - The Dock icon (`DockIcon.swift`) is always set at run time (256 px in an 8-bit context, 256 KB), even when it matches the icon `build.sh` baked in (`OAIconStyle`, `OAIconLook`), so it never shows in macOS 26's gray box for icons it can't use as they are. The bundle's `.icns` (`AppIconBundleArt`) stays out of that box too: full-color PNGs (macOS 26 boxes grayscale ones), the tile on the 824-in-1024 grid, no shadow or outline. Check with `NSWorkspace.shared.icon(forFile:)` on a fresh copy with its own bundle id (icons are cached).
  - App icons: 10 drawn styles in black and white, each in a Light look (white tile) and a Dark look (black tile), in `AppIconArt.swift` (shared with `tools/make_icon.swift`, so SwiftUI only, no SF Symbols: their license bars icon use). Settings › Icon picks style and look; the look is the user's choice and doesn't follow the system's dark mode. `DockIcon.swift` shows the choice in the Dock. `build.sh` bakes the choice (or `APP_ICON=<style>`, `APP_ICON_LOOK=light|dark`) into the `.icns`.
  - Settings: keys, defaults, and option enums in `Settings.swift`; the window in `SettingsView.swift`; per-project name, key, icon, color, and labels in `ProjectSettingsView.swift`. Views read settings with `@AppStorage`; the model reads `model.defaults`. Test runs use their own cleared defaults suite.
  - Design: task ids like `WEB-12`, type icons, colored state icons, signal-bar priorities, bordered property chips, Filters and Display menus, cycles and modules. Keep it lean: no members, views, pages, or analytics dashboards.
- `samples/sample-data.json` is an export file with test data (5 projects, cycles, modules, labels). A Rust test imports it, so keep it in step with the export format.
- Lanes: every project has one Backlog lane plus board lanes typed To Do, In Progress, or Done. A task's status is always its lane's type; Rust keeps them in sync.
- `site/` the website: one landing page (`index.html`, `styles.css`, `main.js`, and `theme.js`, a working copy of the theme editor that recolors a small window), plain HTML/CSS/JS with no build step, showing the app's light look. `site/shared/` holds `facts.js` (the numbers and links), `clips/` (videos), `shots/`, and `icons/`. Downloads link to `releases/latest/download/OpenBoard.dmg`.

## Toolchain

- Command Line Tools only, no Xcode. Rust via Homebrew `rustup` (keg-only: `/opt/homebrew/opt/rustup/bin`; `build.sh` adds it to PATH).
- Use `@ViewState`, not `@State`: the `@State` macro needs Xcode's SwiftUIMacros plugin. See `ViewState.swift`.
- Run cargo from inside `core/` so `core/.cargo/config.toml` (macOS 15 deployment target) and `core/uniffi.toml` apply.
- Minimum macOS 15: keep `Package.swift`, `Info.plist.in`, and `core/.cargo/config.toml` in sync.

## Build and check

- Rust tests: `cd core && cargo test`. Every rule gets a test here first. The core is formatted with `cargo fmt` (`core/rustfmt.toml`) and has no clippy warnings; CI checks both (`cargo clippy --all-targets -- -D warnings`).
- Agents: the command is the app's own executable started under the name `openboard` (`Entry.swift` checks the name and calls `run_command_line`, which is `core/src/cli.rs`; `src/bin/openboard.rs` is the same for `cargo run` and CI). `build.sh` makes `OpenBoard.app/Contents/Helpers/openboard` a link to `MacOS/OpenBoard` (not in `MacOS/`: the disk ignores case) and links `~/.local/bin/openboard` to it. As an MCP server it rests at about 2 MB. It writes the real store by default; test it with `--store` on a copy in `/tmp` (copy the `-wal` file too). The app polls `PRAGMA data_version` once a second and reloads when another connection wrote; `tools/snap.sh` checks this and logs `AGENT` and `ARCHIVE` lines. Archived tasks (`archived_at`) are left out of `tasks`, search, and the board; `archived_tasks` lists them.
- Build and install: `./build.sh` (`--open` restarts the app, `--dmg` writes `dist/OpenBoard-<version>.dmg`, `--clean` removes all build output and stops). `VERSION=x.y.z` stamps a version (the release workflow passes the tag). Release builds stay small: symbols stripped (`strip`), the snapshot and stress runners and sample data left out of shipped builds (`--dmg`; plain `./build.sh` keeps them for `tools/`), Rust at `opt-level = "s"` (10 % slower than 3 on a 4,000-task search, `"z"` was 60 %), Swift at `-Osize`, and the system SQLite instead of a bundled copy (macOS only; Linux CI bundles it). The shipped app is 3.6 MB (`./build.sh --dmg`; a local build with test tools is 3.9 MB). After changes that could move the size or idle CPU and memory, measure again and update `site/shared/facts.js` and the README table.
- Memory: `tools/stress.sh [rounds] [actions] [store]` repeats everyday actions (`Testing/StressRunner.swift`; `APP_STRESS_VIEWS=1` counts the window's AppKit views and layers) and prints footprint and malloc per round; it must level off, not climb. The opt-in actions `theme`, `icon`, `plist`, `sheets`, and `sidebar` open and close those (`popovers alive` should stay 0 or 1); `menu`, `swipe`, and `overlays` scan the sidebar with right-clicks (`RIGHTCLICK` lines) after slides, swipes, popovers, and sheets. SwiftUI's `TextField` leaks a few observers each time it joins the window, so fields shown often use `PlainTextField` (`AppKit/`), and views that show one item after another keep their identity instead of `.id(item)`. SwiftUI's `.popover` keeps every popover it showed alive (1 to 3 MB each), so popovers use `appKitPopover` (`AppKit/AppKitPopover.swift`). Board lanes stack their cards lazily. Sidebar rows are tap targets, not `Button`s (a button adds a focus view and focus ring per row). What memory measurement showed, so it isn't redone: an empty window is about 26 MB, the sidebar adds 7 to 9, Home 6 to 7, a board 13 to 15; Liquid Glass costs 0 to 3 MB, SwiftUI `Menu`s 0.4 MB on a board, and allocator settings (`MallocNanoZone`, `malloc_zone_pressure_relief`) nothing. The traffic lights sit at the roomier toolbar position (`TrafficLights` in `AppKit/MainWindow.swift` moves them, since SwiftUI drops a toolbar from a hidden title bar; `WINDOW` lines). The window opts out of Resume (`ApplePersistenceIgnoreState`, `isRestorable = false`): AppKit photographed the whole window after each change (38 MB at a time); `MainWindowSetup` saves the frame by name.
- After every UI change: `tools/snap.sh`, then look at `/tmp/OpenBoard-shots/*-light.png` and `*-dark.png`.
- Tests, seed data (`APP_SEED=1`), and snapshots run only against `APP_STORE` in `/tmp`. Their code lives in `Sources/OpenBoard/Testing/`, compiled only with `TEST_TOOLS` (`TestTools.swift`); `APP_SET=key=value,…` starts a test run with other settings. Never touch the real store in `~/Library/Application Support/OpenBoard/`.
- A change is done when `cargo test` passes, `./build.sh` shows no warnings, and you looked at the light and dark snapshots.

## Rules

- New fields get a migration appended to `MIGRATIONS` in `db.rs` with a default value, so existing data keeps loading. Bump the export `VERSION` in `transfer.rs` when the file shape changes, and keep importing older versions.
- System controls and colors only; the accent is the system accent. SF Symbols for icons inside the app, never in the app icon. `ContentUnavailableView` for empty states.
- Every action has a menu item and a keyboard shortcut (`AppCommands.swift`). ⌘S is our own Hide Sidebar item (no `SidebarCommands()`: there is no split view). SwiftUI re-reads `Commands` only when AppKit updates the menus (before a real key press or when a menu opens); `tools/snap.sh` presses shortcuts through the menu after forcing that update and logs `SHORTCUT`, `SEARCH`, `NEWPROJECT`, `PROJECTMENU`, `PROJECTLIST`, `PINS`, `COMMAND`, `RENAME`, `HISTORY`, `MODAL`, `CREATE`, `MARKDOWN`, and `EDIT` lines to check.
- One thing open over the window at a time: the search bar, every sheet, the theme and icon popovers, and the prompts are model state whose `didSet` calls `opened(_:)` (`AppModel.swift`), which closes the rest. A new one of these gets a `Presentation` case there. `MODAL` lines show ⌘K, ⌘N, and ⌥⌘P swapping, sheets included.
- Avoid `⌘⌫` and other text-editing shortcuts for destructive menu items: they fire while typing in a field.
