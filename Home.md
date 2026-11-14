# 🏠 Home

## 📂 Folders

```dataviewjs
// Icon per root folder: the first keyword found in the folder name wins.
// Add your own pairs here; anything unmatched gets the default folder icon.
const ICONS = {
  daily: "📅", journal: "📅", diary: "📅",
  project: "🚀", work: "💼", area: "🧭",
  resource: "📚", reference: "📚", book: "📚", reading: "📚",
  archive: "🗄️", inbox: "📥", template: "🧩",
  attachment: "📎", asset: "📎", image: "🖼️", file: "📎",
  people: "👥", person: "👥", meeting: "🗓️",
  idea: "💡", note: "📝", personal: "🌱", health: "💪",
  finance: "💰", money: "💰", travel: "✈️", recipe: "🍳",
};
const DEFAULT_ICON = "📁";

const iconFor = (name) => {
  const lower = name.toLowerCase();
  const key = Object.keys(ICONS).find((k) => lower.includes(k));
  return key ? ICONS[key] : DEFAULT_ICON;
};

// A folder is opened by showing it in the file explorer, unless it holds a
// note with the same name (a "folder note"), which is opened instead.
const openFolder = (folder) => {
  const folderNote = app.vault.getAbstractFileByPath(`${folder.path}/${folder.name}.md`);
  if (folderNote) return app.workspace.openLinkText(folderNote.path, "", false);
  const explorer = app.internalPlugins?.getPluginById("file-explorer")?.instance;
  if (explorer?.revealInFolder) explorer.revealInFolder(folder);
};

const folders = app.vault.getRoot().children
  .filter((f) => Array.isArray(f.children))
  .sort((a, b) => a.name.localeCompare(b.name));

const grid = document.createElement("div");
grid.style.cssText = "display:flex;flex-wrap:wrap;gap:10px;";

for (const folder of folders) {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.title = `Open ${folder.name}`;
  btn.style.cssText =
    "display:flex;flex-direction:column;align-items:center;justify-content:center;gap:6px;" +
    "width:104px;height:auto;min-height:88px;padding:12px 8px;cursor:pointer;" +
    "background:var(--background-secondary);color:var(--text-normal);" +
    "border:1px solid var(--background-modifier-border);border-radius:10px;box-shadow:none;";
  const icon = document.createElement("span");
  icon.textContent = iconFor(folder.name);
  icon.style.cssText = "font-size:28px;line-height:1;";
  const label = document.createElement("span");
  label.textContent = folder.name;
  label.style.cssText =
    "font-size:var(--font-ui-small,13px);max-width:100%;overflow:hidden;" +
    "text-overflow:ellipsis;white-space:nowrap;";
  btn.append(icon, label);
  btn.addEventListener("click", () => openFolder(folder));
  grid.appendChild(btn);
}

if (folders.length === 0) grid.textContent = "No folders in the vault root yet.";
dv.container.appendChild(grid);
```

## 🕑 Recent notes

```dataviewjs
const PANEL =
  "background:var(--background-secondary);border:1px solid var(--background-modifier-border);" +
  "border-radius:10px;padding:8px 16px;";
dv.container.style.cssText = PANEL;

const here = dv.current()?.file?.path;
const recent = dv.pages()
  .where((p) => p.file.path !== here)
  .sort((p) => p.file.mtime, "desc")
  .limit(5);

dv.table(
  ["Note", "Folder", "Modified"],
  recent.map((p) => [p.file.link, p.file.folder || "/", p.file.mtime.toRelative()])
);
```

## ✅ Open tasks

```dataviewjs
// Unchecked tasks from the most recently edited notes, newest note first.
const MAX_TASKS = 15;

const PANEL =
  "background:var(--background-secondary);border:1px solid var(--background-modifier-border);" +
  "border-left:4px solid var(--interactive-accent);border-radius:10px;padding:8px 16px;";
dv.container.style.cssText = PANEL;

const here = dv.current()?.file?.path;
const tasks = dv.pages()
  .where((p) => p.file.path !== here)
  .sort((p) => p.file.mtime, "desc")
  .file.tasks
  .where((t) => !t.completed && t.text.trim().length > 0)
  .limit(MAX_TASKS);

if (tasks.length === 0) {
  dv.paragraph("🎉 No open tasks.");
} else {
  dv.taskList(tasks, false);
}
```

## 📅 Daily notes

```dataviewjs
const m = window.moment;

// Folder and date format come from Settings → Daily notes.
const opts = app.internalPlugins?.getPluginById("daily-notes")?.instance?.options ?? {};
const FORMAT = opts.format || "YYYY-MM-DD";
const FOLDER = (opts.folder || "").replace(/^\/+|\/+$/g, "");
const pathFor = (day) => `${FOLDER ? FOLDER + "/" : ""}${day.format(FORMAT)}.md`;
const noteFor = (day) => app.vault.getAbstractFileByPath(pathFor(day));

dv.container.style.cssText =
  "background:var(--background-secondary);border:1px solid var(--background-modifier-border);" +
  "border-radius:10px;padding:12px 16px;max-width:420px;";

const root = document.createElement("div");
dv.container.appendChild(root);

let month = m().startOf("month");

const navButton = (text, title, onClick) => {
  const b = document.createElement("button");
  b.type = "button";
  b.textContent = text;
  b.title = title;
  b.style.cssText =
    "cursor:pointer;background:transparent;border:none;box-shadow:none;" +
    "color:var(--text-muted);padding:4px 10px;height:auto;font-size:1em;";
  b.addEventListener("click", onClick);
  return b;
};

function render() {
  root.replaceChildren();
  const today = m();

  const header = document.createElement("div");
  header.style.cssText = "display:flex;align-items:center;gap:4px;margin-bottom:8px;";
  const title = document.createElement("strong");
  title.textContent = month.format("MMMM YYYY");
  title.style.cssText = "flex:1;";
  header.append(
    title,
    navButton("‹", "Previous month", () => { month = month.clone().subtract(1, "month"); render(); }),
    navButton("Today", "Jump to this month", () => { month = m().startOf("month"); render(); }),
    navButton("›", "Next month", () => { month = month.clone().add(1, "month"); render(); })
  );
  root.appendChild(header);

  const grid = document.createElement("div");
  grid.style.cssText = "display:grid;grid-template-columns:repeat(7,1fr);gap:4px;text-align:center;";

  for (const name of m.weekdaysMin(true)) {
    const head = document.createElement("div");
    head.textContent = name;
    head.style.cssText = "font-size:0.8em;color:var(--text-faint);padding:2px 0;";
    grid.appendChild(head);
  }

  const last = month.clone().endOf("month").endOf("week");
  for (let day = month.clone().startOf("week"); !day.isAfter(last, "day"); day = day.clone().add(1, "day")) {
    const inMonth = day.isSame(month, "month");
    const isToday = day.isSame(today, "day");
    const note = noteFor(day);
    const clickable = Boolean(note) || isToday;

    const cell = document.createElement("div");
    cell.textContent = day.format("D");
    cell.style.cssText =
      "display:flex;align-items:center;justify-content:center;aspect-ratio:1;" +
      "border-radius:50%;font-size:0.9em;border:2px solid transparent;";

    if (isToday) {
      cell.style.background = "var(--interactive-accent)";
      cell.style.color = "var(--text-on-accent)";
      cell.style.fontWeight = "700";
      cell.title = note ? "Today: open daily note" : "Today: create daily note";
    } else if (note) {
      cell.style.color = "var(--text-accent)";
      cell.style.fontWeight = "600";
      cell.style.borderColor = "var(--background-modifier-border)";
      cell.title = `Open ${note.basename ?? day.format(FORMAT)}`;
    } else {
      cell.style.color = inMonth ? "var(--text-muted)" : "var(--text-faint)";
    }
    if (!inMonth) cell.style.opacity = "0.45";

    if (clickable) {
      const target = day.clone();
      cell.style.cursor = "pointer";
      cell.addEventListener("click", () => {
        const existing = noteFor(target);
        if (existing) app.workspace.openLinkText(existing.path, "", false);
        else app.commands.executeCommandById("daily-notes"); // creates today's note
      });
    }
    grid.appendChild(cell);
  }
  root.appendChild(grid);

  const legend = document.createElement("div");
  legend.textContent = "Filled circle: today · Outlined: has a daily note";
  legend.style.cssText = "margin-top:8px;font-size:0.75em;color:var(--text-faint);";
  root.appendChild(legend);
}

render();
```
