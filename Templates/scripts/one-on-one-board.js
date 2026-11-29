// 1-on-1 board — a Dataview view shared by every weekly 1-on-1 note.
//
// Usage inside a note:
//   ```dataviewjs
//   await dv.view("Templates/scripts/one-on-one-board", { mode: "horizon" })
//   ```
// Modes:
//   "horizon"  – open tasks sorted into This week / Upcoming / Long term (default)
//   "category" – open tasks as tables in the order of the boss's work-plan sheet
//   "done"     – tasks checked off in the last `days` days (default 7), for "wins"
//
// Tasks are collected from every note whose frontmatter has `type: 1on1`
// (the template folder itself is skipped), so anything not checked off carries
// forward week to week automatically.
//
// Per-task fields (all optional, typed anywhere on the task line):
//   [when:: now | soon | later]      this week / upcoming / long term
//   [priority:: high | med | low]    also accepts 1/2/3, or ⏫ 🔼 🔽
//   [due:: 2026-12-15]               also accepts the 📅 2026-12-15 emoji
// A task's category is the heading it sits under. Indented subtasks inherit
// their parent's timeframe unless they have their own `when` or `due`.

const opts = Object.assign({ mode: "horizon", days: 7 }, typeof input === "object" && input ? input : {});

// ---- Settings ---------------------------------------------------------------
const TEMPLATE_FOLDER = "Templates";
const UPCOMING_WEEKS = 8; // a due date inside this window counts as "Upcoming"
const DEFAULT_HORIZON = "now"; // tasks with no `when` and no `due`

// Same order as the work-plan sheet.
const CATEGORIES = [
  "Program Systems & Process Mgt",
  "Core Team/Volunteer development",
  "Governance & Cmte Support",
  "Partnership & Cmty Engagement",
  "Homeowner Ed/DIY & Home TEC",
  "Financial Stewardship & Funding Support",
  "Leadership & Supervision",
  "Other Admin",
];

const HORIZONS = [
  { key: "now", icon: "🔥", title: "This week", accent: "var(--color-red)" },
  { key: "soon", icon: "📆", title: "Upcoming", accent: "var(--color-orange)" },
  { key: "later", icon: "🔭", title: "Long term", accent: "var(--color-blue)" },
];

const HORIZON_ALIASES = {
  now: "now", "this week": "now", week: "now", current: "now", today: "now",
  soon: "soon", upcoming: "soon", next: "soon", "next week": "soon",
  later: "later", "long term": "later", "long-term": "later", longterm: "later", someday: "later",
};
const PRIORITY_ALIASES = {
  high: 1, h: 1, "1": 1, p1: 1, urgent: 1,
  med: 2, medium: 2, m: 2, "2": 2, p2: 2, normal: 2,
  low: 3, l: 3, "3": 3, p3: 3,
};
const PRIORITY_LABEL = { 1: "🔴 High", 2: "🟡 Med", 3: "🟢 Low", 9: "⚪ —" };

// ---- Helpers ----------------------------------------------------------------
const today = dv.date("today");
// "This week" is a rolling 7 days, so prepping on a Sunday still shows Monday–Friday.
const weekEnd = today.plus({ days: 7 }).endOf("day");
const upcomingEnd = today.plus({ weeks: UPCOMING_WEEKS });

const norm = (v) => (v == null ? "" : String(v)).trim().toLowerCase().replace(/\s+/g, " ");
const first = (v) => (Array.isArray(v) ? v[0] : v);
const keyOf = (t) => `${t.path}:${t.line}`;

const dueOf = (t) => {
  const raw = first(t.due);
  if (!raw) return null;
  const d = dv.date(raw);
  return d && d.isValid !== false ? d : null;
};

const priorityOf = (t) => {
  const p = PRIORITY_ALIASES[norm(first(t.priority))];
  if (p) return p;
  if (/[⏫🔺]/u.test(t.text)) return 1;
  if (/🔼/u.test(t.text)) return 2;
  if (/[🔽⏬]/u.test(t.text)) return 3;
  return 9;
};

const categoryOf = (t) => {
  const heading = (t.section && t.section.subpath) || "";
  const h = norm(heading);
  const match = CATEGORIES.find((c) => norm(c) === h || h.startsWith(norm(c)));
  return match || heading || "Uncategorised";
};

// Task text without the inline fields / Tasks-plugin emoji, for tables.
const cleanText = (text) =>
  text
    .replace(/\[[^\]\[]*::[^\]]*\]/g, "")
    .replace(/\([^()]*::[^)]*\)/g, "")
    .replace(/[📅⏳🛫✅➕]️?\s*\d{4}-\d{2}-\d{2}/gu, "")
    .replace(/[⏫🔺🔼🔽⏬]/gu, "")
    .replace(/\s{2,}/g, " ")
    .trim();

// ---- Collect tasks ----------------------------------------------------------
const pages = dv.pages().array().filter(
  (p) => norm(p.type) === "1on1" && !p.file.path.startsWith(TEMPLATE_FOLDER + "/")
);
const all = pages.flatMap((p) => Array.from(p.file.tasks || []));
const byKey = new Map(all.map((t) => [keyOf(t), t]));
const parentOf = (t) => (t.parent != null ? byKey.get(`${t.path}:${t.parent}`) : undefined);

const isOpen = (t) => !t.completed && t.status !== "-" && cleanText(t.text).length > 0;

const horizonCache = new Map();
const horizonOf = (t) => {
  const k = keyOf(t);
  if (horizonCache.has(k)) return horizonCache.get(k);
  let h = HORIZON_ALIASES[norm(first(t.when))] || null;
  const due = dueOf(t);
  if (due) {
    if (due <= weekEnd) h = "now"; // due (or overdue) this week always surfaces now
    else if (due <= upcomingEnd && h !== "now") h = "soon";
    else if (!h) h = "later";
  }
  if (!h) {
    const parent = parentOf(t);
    h = parent ? horizonOf(parent) : DEFAULT_HORIZON;
  }
  horizonCache.set(k, h);
  return h;
};

const sortTasks = (list) =>
  list.sort((a, b) => {
    const pa = priorityOf(a), pb = priorityOf(b);
    if (pa !== pb) return pa - pb;
    const da = dueOf(a), db = dueOf(b);
    if (da && db && +da !== +db) return da - db;
    if (da && !db) return -1;
    if (!da && db) return 1;
    return a.text.localeCompare(b.text);
  });

const open = all.filter(isOpen);

// ---- Rendering helpers -------------------------------------------------------
const panel = (accent) => {
  const box = dv.el("div", "");
  box.style.cssText =
    "background:var(--background-secondary);border:1px solid var(--background-modifier-border);" +
    `border-left:4px solid ${accent || "var(--interactive-accent)"};border-radius:10px;` +
    "padding:6px 16px 10px;margin:0 0 14px;";
  return box;
};
const muted = (parent, text) => {
  const el = document.createElement("div");
  el.textContent = text;
  el.style.cssText = "color:var(--text-muted);font-size:0.85em;margin:2px 0 6px;";
  parent.appendChild(el);
  return el;
};
const heading = (parent, level, text) => {
  const el = document.createElement(`h${level}`);
  el.textContent = text;
  el.style.cssText = "margin:10px 0 4px;";
  parent.appendChild(el);
  return el;
};
// dv.taskList renders into dv.container; move the output into a panel.
const taskListInto = async (parent, tasks) => {
  const before = dv.container.childElementCount;
  await dv.taskList(tasks, false);
  while (dv.container.childElementCount > before) {
    parent.appendChild(dv.container.children[before]);
  }
};
const categoryOrder = (cat) => {
  const i = CATEGORIES.indexOf(cat);
  return i === -1 ? CATEGORIES.length : i;
};
const groupByCategory = (tasks) => {
  const groups = new Map();
  for (const t of tasks) {
    const c = categoryOf(t);
    if (!groups.has(c)) groups.set(c, []);
    groups.get(c).push(t);
  }
  return [...groups.entries()].sort((a, b) => categoryOrder(a[0]) - categoryOrder(b[0]) || a[0].localeCompare(b[0]));
};
const fmtDue = (d) => {
  if (!d) return "";
  const days = Math.round(d.diff(today, "days").days);
  if (days < 0) return `⚠️ ${d.toFormat("LLL d")} (overdue)`;
  if (days === 0) return `${d.toFormat("LLL d")} (today)`;
  return d.toFormat("ccc LLL d");
};

// ---- Modes -------------------------------------------------------------------
if (opts.mode === "horizon") {
  const overdue = open.filter((t) => { const d = dueOf(t); return d && d < today; }).length;
  const high = open.filter((t) => horizonOf(t) === "now" && priorityOf(t) === 1).length;
  dv.paragraph(
    `**${open.length}** open · **${high}** high-priority this week` +
      (overdue ? ` · ⚠️ **${overdue}** overdue` : "") +
      ` · this week = through ${weekEnd.toFormat("ccc LLL d")}`
  );

  for (const h of HORIZONS) {
    const tasks = open.filter((t) => horizonOf(t) === h.key);
    const box = panel(h.accent);
    heading(box, 3, `${h.icon} ${h.title} (${tasks.length})`);
    if (tasks.length === 0) {
      muted(box, "Nothing here.");
      continue;
    }
    for (const [cat, list] of groupByCategory(tasks)) {
      heading(box, 5, cat);
      // Subtasks whose parent goal lives in another timeframe: show what they lead to.
      const own = [], toward = new Map();
      for (const t of sortTasks(list)) {
        const parent = parentOf(t);
        if (parent && isOpen(parent) && horizonOf(parent) !== h.key) {
          const k = keyOf(parent);
          if (!toward.has(k)) toward.set(k, { parent, items: [] });
          toward.get(k).items.push(t);
        } else own.push(t);
      }
      if (own.length) await taskListInto(box, own);
      for (const { parent, items } of toward.values()) {
        const ph = HORIZONS.find((x) => x.key === horizonOf(parent));
        muted(box, `↳ toward ${ph.icon} ${ph.title.toLowerCase()} goal: ${cleanText(parent.text)}`);
        await taskListInto(box, items);
      }
    }
  }
} else if (opts.mode === "category") {
  const rank = { now: 0, soon: 1, later: 2 };
  const label = Object.fromEntries(HORIZONS.map((h) => [h.key, `${h.icon} ${h.title}`]));
  const groups = new Map(CATEGORIES.map((c) => [c, []]));
  for (const t of open) {
    const c = categoryOf(t);
    if (!groups.has(c)) groups.set(c, []);
    groups.get(c).push(t);
  }
  for (const [cat, list] of groups) {
    dv.header(4, `${cat} (${list.length})`);
    if (!list.length) { dv.paragraph("—"); continue; }
    sortTasks(list).sort((a, b) => rank[horizonOf(a)] - rank[horizonOf(b)]);
    dv.table(
      ["Task", "When", "Priority", "Due", "From"],
      list.map((t) => [
        (parentOf(t) ? "↳ " : "") + cleanText(t.text),
        label[horizonOf(t)],
        PRIORITY_LABEL[priorityOf(t)],
        fmtDue(dueOf(t)),
        t.link,
      ])
    );
  }
} else if (opts.mode === "done") {
  const since = today.minus({ days: opts.days });
  const done = all.filter((t) => {
    if (!t.completed) return false;
    const c = first(t.completion);
    const d = c ? dv.date(c) : null;
    return d && d >= since;
  });
  if (!done.length) {
    dv.paragraph(
      `*Nothing checked off in the last ${opts.days} days.* ` +
        "Completion dates are recorded when you tick a box on the board (Dataview setting " +
        "*Automatic task completion tracking*) or with the Tasks plugin."
    );
  } else {
    for (const [cat, list] of groupByCategory(done)) {
      dv.header(5, cat);
      await dv.taskList(list, false);
    }
  }
} else {
  dv.paragraph(`Unknown mode "${opts.mode}". Use "horizon", "category" or "done".`);
}
