# Ideas for later

A list of possible features, not a plan. Sizes are rough: **S** is about an afternoon, **M** a day or
two, **L** several days. Ideas that are already built (undo, offline desktop, the weekly review,
Today with check-in reminders) have been taken out.

### Planning and dates
| Idea | How it could work | Size |
|---|---|---|
| **Recurring work items** | A repeat rule ("every Monday", "monthly on the 1st") on a work item. Marking it done makes the next one with the next due date. | M |
| **Calendar view** | A month grid of due dates. Drag a card to a day to change its date; TBD items sit in a side list. | M–L |
| **Start dates** | An optional start date, so a work item covers a span. It feeds the calendar and an "upcoming" filter. | S–M |
| **Due-date reminders** | A notification a set time before a work item is due. Desktop notifications and ntfy phone pushes already work for the Today check-ins, so this only adds the timing. | S–M |
| **TBD nudges** | Home lists items that have been TBD for more than two weeks, so they don't sit forever. | S |

### Work items
| Idea | How it could work | Size |
|---|---|---|
| **Checklist progress on cards** | Count the `- [ ]` lines in the notes and show "2/5" on the card. Nothing new is stored. | S |
| **Links between work items** | `OB-12` written in notes becomes a link, and the other item shows "Mentioned in OB-7". | S–M |
| **Blocked by** | "OB-9 blocked by OB-3", with a small lock on the card until OB-3 is done. | M |
| **Images in notes** | Paste a picture into the notes. It's saved next to the data, or on the server when you sync. | M–L |
| **Quick add** | Type `Fix login !high #Bug @Launch due:fri` and it fills in the priority, label, module and date. It works the same in the app, the web app and `openboard add`. | M |

### Board
| Idea | How it could work | Size |
|---|---|---|
| **Select several, change all** | Shift- or Ctrl-click cards, then move, label, re-date or archive them together. | M |
| **Lane limits** | "In Progress: at most 3", and the lane header turns orange when it's over. | S |
| **Rows by module** | An option to split the Kanban into one row per module. | M |
| **Saved filters** | Name a filter ("Bugs due this week") and pin it to the sidebar. | S–M |

### Export, sharing and Obsidian
| Idea | How it could work | Size |
|---|---|---|
| **Automatic export to an Obsidian vault** | Pick a folder and a preset, and the board's `.md` file is rewritten whenever the board changes. | M |
| **Markdown import** | Paste a checklist or a list of headings and get work items, which is the reverse of the export. | M |
| **PDF / print of the Work plan** | Print the cards to PDF, three to a row, from the export sheet. | S–M |
| **Work plan on share links** | A read-only share link can show the board as Work plan cards, for clients or teammates. | S |
| **Calendar feed** | Your server provides a private calendar link of due dates to subscribe to in Google or Apple Calendar. | S–M |
| **CSV export** | For spreadsheets. | S |

### Sync, server and phone
| Idea | How it could work | Size |
|---|---|---|
| **Web app that opens offline** | The web app can already go on the home screen with its icon. A service worker would let it open, and show the last copy, with no connection. | M |
| **Server backups somewhere else** | The server already keeps 14 daily backups next to its data. It could also copy them to a second place, such as another TrueNAS dataset. | S–M |
| **Update check** | The desktop app says "0.2.8 is available" with a link. | S |
| **Windows installer, Flathub listing** | Easier installs and updates than downloading from GitHub. | M each |

### Agents
| Idea | How it could work | Size |
|---|---|---|
| **Presets for agents** | Agents can already export with a preset by name. They could also list and save presets, and write the file straight to a folder. | S |

### Two that go against the project's own guidelines
AGENTS.md asks to keep the app lean, with "no members, views, pages, or analytics dashboards". These
ideas push on that, so they're worth deciding on purpose:
- **Charts** (done per week, burndown). The weekly review already covers the lean version.
- **Several people on one board.** Read-only share links already cover most of this.
