// OpenBoard web app. Plain JavaScript, no build step. The server (openboard-server) owns the data and
// its rules; this page shows it and sends one action per change. Every open page reloads within a
// second when anything changes, from any device or from the `openboard` command.
'use strict';

/* ================= Helpers ================= */

const $ = (sel, el = document) => el.querySelector(sel);
const $$ = (sel, el = document) => [...el.querySelectorAll(sel)];
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
const ic = (name, cls = '') => `<i class="ic ${cls}" style="--i:url(/icons/ui/${name}.svg)"></i>`;
const phone = () => matchMedia('(max-width: 760px)').matches;
const mac = /Mac|iPhone|iPad/.test(navigator.platform);
const MOD = mac ? '⌘' : 'Ctrl ';
const byOrder = (a, b) => a.sort_order - b.sort_order;
function groupBy(list, key) {
  const map = new Map();
  for (const item of list) {
    const k = item[key];
    if (!map.has(k)) map.set(k, []);
    map.get(k).push(item);
  }
  for (const items of map.values()) items.sort(byOrder);
  return map;
}

/* ================= Constants ================= */

// Apple's system colors, which project and label colors are named after (light values, as the
// desktop app uses for theme gradients).
const TOKEN_HEX = { indigo: '#5856D6', blue: '#007AFF', teal: '#30B0C7', green: '#34C759', yellow: '#FFCC00', orange: '#FF9500', red: '#FF3B30', pink: '#FF2D55', purple: '#AF52DE', gray: '#8E8E93' };
const TOKENS = Object.keys(TOKEN_HEX);
const tokenVar = (t) => (TOKEN_HEX[t] ? `var(--${t})` : 'var(--gray)');
const STATUSES = ['backlog', 'todo', 'doing', 'done'];
const STATUS_NAME = { backlog: 'Backlog', todo: 'To Do', doing: 'In Progress', done: 'Done' };
const PRIORITIES = ['none', 'low', 'medium', 'high', 'urgent'];
const PRIORITY_NAME = { none: 'No priority', low: 'Low', medium: 'Medium', high: 'High', urgent: 'Urgent' };
const PRIORITY_COLOR = { none: 'var(--text-3)', low: 'var(--blue)', medium: 'var(--yellow)', high: 'var(--orange)', urgent: 'var(--red)' };
const KINDS = ['task', 'feature', 'improvement', 'bug'];
const KIND_NAME = { task: 'Task', feature: 'Feature', improvement: 'Improvement', bug: 'Bug' };
const KIND_COLOR = { task: 'blue', feature: 'indigo', improvement: 'green', bug: 'red' };
const KIND_ICON = { task: 'square-check', feature: 'sparkles', improvement: 'square-arrow-up-right', bug: 'bug' };
const ACCENTS = { blue: '#0A84FF', purple: '#BF5AF2', pink: '#FF375F', red: '#FF453A', orange: '#FF9F0A', yellow: '#FFD60A', green: '#30D158', teal: '#40C8E0', indigo: '#5E5CE6', graphite: '#8E8E93' };
const EMOJI = ['🚀', '✨', '🔥', '💡', '🎯', '📌', '📚', '🧠', '🛠️', '🎨', '🏠', '💼', '🌱', '⭐', '❤️', '🎵', '📷', '✈️', '🍳', '💰', '🧪', '🐛', '📦', '🗂️'];
let PROJECT_ICONS = {}; // SF Symbol name -> Lucide icon, from the server.

/* ================= Settings and view (per device) ================= */

const DEFAULTS = {
  shortcuts: {},
  appearance: 'system', accent: 'blue', cardDensity: 'comfortable', showTaskID: true, showPriority: true,
  showDueDate: true, showLabels: true, showModule: true, workLayout: 'board', newTaskPosition: 'top',
  confirmDeletes: true, themeTint: 'all', cardStyle: 'glass', pageFrame: true, sidebarVisible: true, folded: {},
};
const settings = { ...DEFAULTS, ...readJSON('openboard.settings') };
const saved = readJSON('openboard.view');
const view = {
  project: saved.project || null, page: saved.page || 'work', task: null, panelTab: 'details',
  module: saved.module || null, label: saved.label || null, priorities: [], kinds: [], drawer: false,
};
let overlay = null; // the one sheet open over the window
function readJSON(key) {
  try { return JSON.parse(localStorage.getItem(key) || '{}') || {}; } catch { return {}; }
}
function saveSettings() { localStorage.setItem('openboard.settings', JSON.stringify(settings)); }
function saveView() { localStorage.setItem('openboard.view', JSON.stringify({ project: view.project, page: view.page, module: view.module, label: view.label })); }
function setSetting(key, value) { settings[key] = value; saveSettings(); applySettings(); render(); }

/* ================= Data ================= */

let D = null; // the server's state
const I = {}; // lookups built from it
let revision = -1;
const histories = new Map(); // task id -> its changes
let archived = null; // archived tasks of the current project

function index() {
  I.project = new Map(D.projects.map((p) => [p.id, p]));
  I.active = D.projects.filter((p) => !p.archived).sort(byOrder);
  I.lanes = groupBy(D.lanes, 'project_id');
  I.lane = new Map(D.lanes.map((l) => [l.id, l]));
  I.labels = groupBy(D.labels, 'project_id');
  I.label = new Map(D.labels.map((l) => [l.id, l]));
  I.modules = groupBy(D.modules, 'project_id');
  I.module = new Map(D.modules.map((m) => [m.id, m]));
  I.task = new Map(D.tasks.map((t) => [t.id, t]));
  I.byLane = groupBy(D.tasks, 'lane_id');
  I.tasks = groupBy(D.tasks, 'project_id');
  I.pins = groupBy(D.pins, 'project_id');
  indexTime();
}

const project = () => I.project?.get(view.project);
const lanesOf = (pid) => I.lanes.get(pid) || [];
const tasksOf = (pid) => I.tasks.get(pid) || [];
const labelsOf = (pid) => I.labels.get(pid) || [];
const modulesOf = (pid) => I.modules.get(pid) || [];
const ref = (t) => `${I.project.get(t.project_id)?.key || ''}-${t.number}`;

async function api(op, args = {}) {
  const response = await fetch('/api/call', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ op, ...args }) });
  const body = await response.json().catch(() => ({ error: `The server answered ${response.status}.` }));
  if (response.status === 401) { showLogin(); throw new Error(body.error); }
  if (!response.ok) { toast(body.error || 'That didn’t work.', true); throw new Error(body.error); }
  return body;
}
// For actions whose result the page doesn't need: errors show as a toast and the page reloads.
function send(op, args) { return api(op, args).catch(() => load()); }

let loading = null, loadAgain = false;
async function load() {
  if (loading) { loadAgain = true; return loading; }
  loading = (async () => {
    try {
      const response = await fetch('/api/state', { cache: 'no-store' });
      if (response.status === 401) return showLogin();
      if (!response.ok) throw new Error(response.statusText);
      D = await response.json();
      revision = D.revision;
      index();
      if (!project() || project().archived) view.project = I.active[0]?.id || null;
      if (view.task && !I.task.has(view.task)) view.task = null;
      if (view.page === 'archive' && project()) archived = await api('archived_tasks', { project_id: view.project }).catch(() => []);
      if (view.task && view.panelTab === 'history') loadHistory(view.task);
      setOffline(false);
      document.getElementById('app').classList.remove('loading');
      render();
    } catch {
      setOffline(true);
    } finally {
      loading = null;
      if (loadAgain) { loadAgain = false; load(); }
    }
  })();
  return loading;
}

let events = null;
function connect() {
  events?.close();
  events = new EventSource('/api/events');
  events.addEventListener('revision', (e) => { if (Number(e.data) !== revision) load(); });
  events.onopen = () => setOffline(false);
  events.onerror = () => { if (events.readyState === EventSource.CLOSED) setTimeout(connect, 3000); setOffline(true); };
}
document.addEventListener('visibilitychange', () => {
  // Phones pause pages in the background; catch up when it comes back.
  if (document.visibilityState === 'visible') { load(); if (!events || events.readyState === EventSource.CLOSED) connect(); }
});

function setOffline(off) {
  let badge = $('.offline');
  if (off && !badge && D) { badge = document.createElement('div'); badge.className = 'offline'; badge.textContent = 'Reconnecting…'; document.body.append(badge); }
  if (!off) badge?.remove();
}

async function loadHistory(id) {
  try { histories.set(id, await api('history', { id })); if (view.task === id) renderPanel(); } catch { /* shown as a toast */ }
}

/* ================= Dates ================= */

const pad = (n) => String(n).padStart(2, '0');
const dayString = (d) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const today = () => dayString(new Date());
const parseDay = (s) => { const [y, m, d] = s.split('-').map(Number); return new Date(y, m - 1, d); };
const daysFromToday = (s) => Math.round((parseDay(s) - parseDay(today())) / 86400000);
// A due date can be TBD: decided later, but not "no date".
const TBD = 'TBD';
const isDay = (s) => !!s && s !== TBD;
function shortDay(s) {
  if (s === TBD) return TBD;
  const n = daysFromToday(s);
  if (n === 0) return 'Today';
  if (n === 1) return 'Tomorrow';
  if (n === -1) return 'Yesterday';
  const d = parseDay(s);
  const sameYear = d.getFullYear() === new Date().getFullYear();
  return d.toLocaleDateString(undefined, sameYear ? { month: 'short', day: 'numeric' } : { month: 'short', day: 'numeric', year: 'numeric' });
}
function dueTone(t) {
  if (!isDay(t.due_date)) return 0;
  if (t.status === 'done') return 1;
  const n = daysFromToday(t.due_date);
  return n < 0 ? 3 : n <= 1 ? 2 : 1;
}
function when(ms) {
  const d = new Date(ms);
  const mins = Math.round((Date.now() - ms) / 60000);
  if (mins < 1) return 'Just now';
  if (mins < 60) return `${mins} min ago`;
  const time = d.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  const days = daysFromToday(dayString(d));
  if (days === 0) return `Today, ${time}`;
  if (days === -1) return `Yesterday, ${time}`;
  return `${d.toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: d.getFullYear() === new Date().getFullYear() ? undefined : 'numeric' })}, ${time}`;
}
function greeting() {
  const h = new Date().getHours();
  return h >= 5 && h < 12 ? 'Good morning' : h >= 12 && h < 18 ? 'Good afternoon' : 'Good evening';
}

/* ================= Theme ================= */

const hexToRgb = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
const rgbToHex = (rgb) => '#' + rgb.map((v) => pad(Math.round(v).toString(16)).toUpperCase().padStart(2, '0').slice(-2)).join('');
const mix = (a, b, t) => rgbToHex(hexToRgb(a).map((v, i) => v + (hexToRgb(b)[i] - v) * t));
function themeStops(p) {
  const colors = (p?.theme_colors || []).filter((c) => /^#[0-9a-f]{6}$/i.test(c));
  if (colors.length === 0) { const c = TOKEN_HEX[p?.color] || TOKEN_HEX.gray; return [c, c, c]; }
  if (colors.length === 1) return [colors[0], colors[0], colors[0]];
  if (colors.length === 2) return [colors[0], mix(colors[0], colors[1], 0.5), colors[1]];
  return colors.slice(0, 3);
}
const systemDark = matchMedia('(prefers-color-scheme: dark)');
const isDark = () => settings.appearance === 'dark' || (settings.appearance === 'system' && systemDark.matches);

function applySettings() {
  const root = document.documentElement.classList;
  root.toggle('dark', isDark());
  root.toggle('compact', settings.cardDensity === 'compact');
  root.toggle('solid-cards', settings.cardStyle === 'solid');
  root.toggle('no-frame', !settings.pageFrame);
  document.documentElement.style.setProperty('--accent', ACCENTS[settings.accent] || ACCENTS.blue);
  applyTheme(project());
}
systemDark.addEventListener('change', applySettings);

function applyTheme(p) {
  const style = document.documentElement.style;
  const [c1, c2, c3] = themeStops(p);
  const dark = isDark();
  const mode = p?.theme_mode || 'auto';
  const sideDark = settings.themeTint === 'off' ? dark : mode === 'dark' || (mode === 'auto' && dark);
  const intensity = (p?.theme_intensity ?? 50) / 100;
  const strength = settings.themeTint === 'off' ? 0 : (0.25 + 0.55 * intensity) * (sideDark ? 0.8 : 1);
  style.setProperty('--c1', c1); style.setProperty('--c2', c2); style.setProperty('--c3', c3);
  style.setProperty('--strength', strength.toFixed(3));
  style.setProperty('--grain', strength > 0 ? (((p?.theme_grain || 0) / 100) * (sideDark ? 0.08 : 0.14)).toFixed(3) : 0);
  document.documentElement.classList.toggle('side-dark', sideDark);
  // The phone's status bar takes the top of the sidebar's color.
  const meta = $$('meta[name=theme-color]');
  const top = mix(sideDark ? '#212123' : '#F6F6F8', c1, strength);
  meta.forEach((m) => { m.content = top; m.removeAttribute('media'); });
}

function makeGrain() {
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 128;
  const ctx = canvas.getContext('2d');
  const image = ctx.createImageData(128, 128);
  for (let i = 0; i < image.data.length; i += 4) {
    const v = Math.random() * 255;
    image.data[i] = image.data[i + 1] = image.data[i + 2] = v;
    image.data[i + 3] = 255;
  }
  ctx.putImageData(image, 0, 0);
  document.documentElement.style.setProperty('--grain-image', `url(${canvas.toDataURL()})`);
}

/* ================= Small pieces ================= */

function glyph(p, big = false) {
  const icon = p?.icon || '';
  const cls = `glyph${big ? ' big' : ''}`;
  if (icon && !/^[\x00-\x7F]/.test(icon)) return `<span class="${cls}">${esc(icon)}</span>`;
  const lucide = PROJECT_ICONS[icon] || PROJECT_ICONS[icon + '.fill'] || (Object.values(PROJECT_ICONS).includes(icon) ? icon : 'folder');
  return `<span class="${cls}" style="color:${tokenVar(p?.color)}"><i class="ic" style="--i:url(/icons/project/${lucide}.svg)"></i></span>`;
}
const kindIcon = (k, size = 16) => `<span class="kind" title="${KIND_NAME[k]}" style="width:${size}px;height:${size}px;border-radius:${size / 4}px;background:color-mix(in srgb, ${tokenVar(KIND_COLOR[k])} 15%, transparent);color:${tokenVar(KIND_COLOR[k])}">${ic(KIND_ICON[k])}</span>`;
function prioIcon(p) {
  if (p === 'urgent') return `<span class="prio urgent" title="Urgent"><b>!</b></span>`;
  if (p === 'none' || !p) return `<span class="prio none" title="No priority"><b></b></span>`;
  const level = PRIORITIES.indexOf(p);
  return `<span class="prio" title="${PRIORITY_NAME[p]}" style="--pc:${PRIORITY_COLOR[p]}">${[1, 2, 3].map((n) => `<i class="${n <= level ? 'on' : ''}"></i>`).join('')}</span>`;
}
function statusIcon(s) {
  if (s === 'doing') return `<span class="status" title="In Progress"><span class="half"></span></span>`;
  const icon = { backlog: 'circle-dashed', todo: 'circle', done: 'circle-check-big' }[s];
  const color = { backlog: 'var(--text-3)', todo: 'var(--text-2)', done: 'var(--indigo)' }[s];
  return `<span class="status" title="${STATUS_NAME[s]}" style="color:${color}">${ic(icon)}</span>`;
}
const labelChip = (l) => `<span class="chip"><i class="dot" style="background:${tokenVar(l.color)}"></i><span>${esc(l.name)}</span></span>`;
function dueChip(t) {
  if (!t.due_date) return '';
  const tone = dueTone(t);
  return `<span class="chip ${tone === 3 ? 'overdue' : tone === 2 ? 'soon' : ''}">${ic('calendar', 's11')}<span>${shortDay(t.due_date)}</span></span>`;
}
function emptyState(icon, title, text, action = '') {
  return `<div class="empty">${ic(icon)}<h3>${esc(title)}</h3>${text ? `<p>${esc(text)}</p>` : ''}${action}</div>`;
}

function filtered(tasks) {
  return tasks.filter((t) =>
    (!view.module || t.module_id === view.module) &&
    (!view.label || t.label_ids.includes(view.label)) &&
    (view.priorities.length === 0 || view.priorities.includes(t.priority)) &&
    (view.kinds.length === 0 || view.kinds.includes(t.kind)));
}
const filtering = () => view.module || view.label || view.priorities.length || view.kinds.length;

/* ================= Rendering ================= */

const typing = (el) => el && (el.tagName === 'TEXTAREA' || (el.tagName === 'INPUT' && !['checkbox', 'radio', 'range', 'color', 'button'].includes(el.type)) || el.isContentEditable);

// Updates a region to new HTML in place: elements that stay keep their focus, typed text, and
// scroll position, so a change from another device never interrupts typing (and the phone's
// keyboard stays up).
const scrollMemory = new Map();
function patch(el, html) {
  const before = new Map();
  $$('[data-scroll]', el).forEach((n) => { before.set(n, n.dataset.scroll); scrollMemory.set(n.dataset.scroll, [n.scrollLeft, n.scrollTop]); });
  const tpl = document.createElement('template');
  tpl.innerHTML = html;
  morphChildren(el, tpl.content);
  $$('[data-scroll]', el).forEach((n) => {
    if (before.get(n) === n.dataset.scroll) return;
    const [left, top] = scrollMemory.get(n.dataset.scroll) || [0, 0];
    n.scrollLeft = left; n.scrollTop = top;
  });
}
function morphChildren(a, b) {
  const old = [...a.childNodes], fresh = [...b.childNodes];
  fresh.forEach((y, i) => { if (old[i]) morph(old[i], y); else a.appendChild(y); });
  for (let i = fresh.length; i < old.length; i++) a.removeChild(old[i]);
}
function morph(x, y) {
  if (x.nodeType !== y.nodeType || x.nodeName !== y.nodeName) { x.replaceWith(y); return; }
  if (x.nodeType !== 1) { if (x.nodeValue !== y.nodeValue) x.nodeValue = y.nodeValue; return; }
  for (const { name } of [...x.attributes]) if (!y.hasAttribute(name)) x.removeAttribute(name);
  for (const { name, value } of [...y.attributes]) if (x.getAttribute(name) !== value) x.setAttribute(name, value);
  if (x.tagName === 'INPUT' || x.tagName === 'TEXTAREA') {
    if (x.type === 'checkbox') x.checked = y.hasAttribute('checked');
    else if (x !== document.activeElement) {
      const value = x.tagName === 'TEXTAREA' ? y.textContent : y.getAttribute('value') ?? '';
      if (x.value !== value) x.value = value;
    }
    if (x.tagName === 'TEXTAREA') return;
  }
  morphChildren(x, y);
}

let renderLater = false;
function render() {
  if (!D) return;
  if (drag) { renderLater = true; return; }
  const app = document.getElementById('app');
  app.classList.toggle('no-sidebar', !settings.sidebarVisible);
  // With the sidebar hidden, a button at the page's top left brings it back.
  const peek = document.getElementById('peek');
  if (peek) peek.title = `Show sidebar${keysText('sidebar') ? ` (${keysText('sidebar')})` : ''}`;
  app.classList.toggle('panel-open', !!view.task);
  app.classList.toggle('drawer', view.drawer);
  applyTheme(project());
  document.title = view.page === 'today' ? 'Today — OpenBoard' : view.page === 'calendar-all' ? 'Calendar — OpenBoard' : view.page === 'home' || !project() ? 'OpenBoard' : `${project().name} — OpenBoard`;
  patch($('#sidebar'), sidebarHTML());
  patch($('#topbar'), topbarHTML());
  patch($('#page'), pageHTML());
  renderPanel();
  renderOverlay();
  if (phone()) syncLaneTabs();
}

/* ---------- Sidebar ---------- */

function sidebarHTML() {
  const p = project();
  const page = view.page;
  const rows = [];
  rows.push(`<button class="row ${page === 'home' ? 'on' : ''}" data-act="go" data-page="home">${ic('house')}<span class="label">Home</span></button>`);
  const openToday = planIds(today()).map(liveTask).filter((t) => t && t.status !== 'done').length;
  rows.push(`<button class="row ${page === 'today' ? 'on' : ''}" data-act="go" data-page="today">${ic('sun')}<span class="label">Today</span><span class="count">${openToday || ''}</span></button>`);
  rows.push(`<button class="row ${page === 'calendar-all' ? 'on' : ''}" data-act="go" data-page="calendar-all">${ic('calendar')}<span class="label">Calendar</span></button>`);
  rows.push(timerRowHTML());
  if (p) {
    const open = tasksOf(p.id).filter((t) => t.status !== 'done').length;
    rows.push(`<div class="space-head">${glyph(p, true)}<span class="name">${esc(p.name)}</span><button class="btn bare round small" data-act="project-menu" title="Project">${ic('ellipsis')}</button></div>`);
    const tab = (id, icon, label, count = '') => `<button class="row ${page === id && !(id === 'work' && (view.module || view.label)) ? 'on' : ''}" data-act="go" data-page="${id}">${ic(icon)}<span class="label">${label}</span>${count !== '' ? `<span class="count">${count}</span>` : ''}</button>`;
    rows.push(tab('overview', 'layout-grid', 'Overview'), tab('work', 'columns-3', 'Work items', open), tab('modules', 'package', 'Modules'), tab('labels', 'tag', 'Labels'), tab('calendar', 'calendar', 'Calendar'), tab('time', 'clock', 'Time'), tab('archive', 'archive', 'Archive'));

    const pins = (I.pins.get(p.id) || []).map((pin) => {
      if (pin.kind === 'task') {
        const t = I.task.get(pin.item_id);
        return t && `<button class="row ${view.task === t.id ? 'on' : ''}" data-act="task" data-id="${t.id}">${kindIcon(t.kind, 15)}<span class="label">${esc(t.title)}</span></button>`;
      }
      const m = I.module.get(pin.item_id);
      return m && `<button class="row" data-act="filter-module" data-id="${m.id}">${ic('package')}<span class="label">${esc(m.name)}</span></button>`;
    }).filter(Boolean);
    if (pins.length) rows.push(section('pins', 'Pinned', pins.join('')));

    const modules = modulesOf(p.id).map((m) => {
      const n = tasksOf(p.id).filter((t) => t.module_id === m.id && t.status !== 'done').length;
      return `<button class="row ${page === 'work' && view.module === m.id ? 'on' : ''}" data-act="filter-module" data-id="${m.id}">${ic('package')}<span class="label">${esc(m.name)}</span><span class="count">${n || ''}</span></button>`;
    }).join('');
    rows.push(section('modules', 'Modules', modules || `<div class="row" style="color:var(--side-text-2)">No modules</div>`, 'new-module'));

    const labels = labelsOf(p.id).map((l) => {
      const n = tasksOf(p.id).filter((t) => t.label_ids.includes(l.id) && t.status !== 'done').length;
      return `<button class="row ${page === 'work' && view.label === l.id ? 'on' : ''}" data-act="filter-label" data-id="${l.id}"><i class="dot" style="background:${tokenVar(l.color)}"></i><span class="label">${esc(l.name)}</span><span class="count">${n || ''}</span></button>`;
    }).join('');
    rows.push(section('labels', 'Labels', labels || `<div class="row" style="color:var(--side-text-2)">No labels</div>`, 'new-label'));
  }
  const dots = I.active.map((q) => `<button class="sdot ${q.id === view.project && page !== 'home' && page !== 'calendar-all' ? 'on' : ''}" data-act="space" data-id="${q.id}" title="${esc(q.name)}">${q.id === view.project ? glyph(q) : '<i class="d"></i>'}</button>`).join('');
  return `
    <div class="side-top">
      <button class="side-search" data-act="search">${ic('search', 's13')}<span>Search</span><kbd>${esc(shortcutKeys('search').map(showKeys)[0] || '')}</kbd></button>
      <button class="btn bare round desktop-only" data-act="toggle-sidebar" title="Hide sidebar${keysText('sidebar') ? ` (${esc(keysText('sidebar'))})` : ''}" style="color:var(--side-text-2)">${ic('panel-left')}</button>
    </div>
    <div class="side-scroll" data-scroll="side">${rows.join('')}</div>
    <div class="spacebar">
      <button class="btn bare round" data-act="projects" title="All projects" style="color:var(--side-text-2)">${ic('list')}</button>
      <div class="dots" data-scroll="dots">${dots}</div>
      <button class="btn bare round" data-act="new-project" title="New project" style="color:var(--side-text-2)">${ic('plus')}</button>
    </div>`;
}

function section(id, title, body, add) {
  const folded = settings.folded[id];
  return `<div class="section"><button class="section-title ${folded ? 'folded' : ''}" data-act="fold" data-id="${id}">${ic('chevron-down', 's11')}${title}${add ? `<span class="add btn bare round small" data-act="${add}" title="New">${ic('plus', 's13')}</span>` : ''}</button>${folded ? '' : body}</div>`;
}

/* ---------- Phone top bar ---------- */

function topbarHTML() {
  const p = project();
  const home = view.page === 'home' || view.page === 'calendar-all' || !p;
  return `
    <button class="btn bare round" data-act="open-drawer" aria-label="Menu">${ic('panel-left')}</button>
    <button class="title" data-act="switch-project">${view.page === 'today' ? `${ic('sun', 's17')}<span>Today</span>` : view.page === 'calendar-all' ? `${ic('calendar', 's17')}<span>Calendar</span>` : home ? `${ic('house', 's17')}<span>Home</span>` : `${glyph(p)}<span>${esc(p.name)}</span>`}${ic('chevron-down', 's11')}</button>
    <button class="btn bare round" data-act="search" aria-label="Search">${ic('search')}</button>
    ${home ? '' : `<button class="btn bare round" data-act="project-menu" aria-label="Project">${ic('ellipsis')}</button>`}`;
}

/* ---------- Pages ---------- */

function pageHTML() {
  const p = project();
  if (view.page === 'today') return todayHTML();
  if (view.page === 'calendar-all') return calendarHTML(null);
  if (!p && view.page !== 'home') {
    return emptyState('folder', 'No projects yet', 'A project holds work items, lanes, labels, and modules.', `<button class="btn primary" data-act="new-project">${ic('plus')} New project</button>`);
  }
  const fab = `<button class="fab" data-act="new-task" aria-label="New work item">${ic('plus')}</button>`;
  switch (view.page) {
    case 'home': return homeHTML() + (p ? fab : '');
    case 'overview': return overviewHTML(p) + fab;
    case 'modules': return modulesHTML(p);
    case 'labels': return labelsHTML(p);
    case 'archive': return archiveHTML(p);
    case 'calendar': return calendarHTML(p.id);
    case 'time': return timeHTML(p);
    default: return workHTML(p) + fab;
  }
}

function pageHead(title, extra = '') {
  return `<div class="page-head"><h1>${title}</h1><span class="grow"></span>${extra}</div>`;
}

function workHTML(p) {
  const lanes = lanesOf(p.id);
  const list = settings.workLayout === 'list';
  const title = view.module ? `${ic('package', 's17')} ${esc(I.module.get(view.module)?.name)}` : view.label ? `<i class="dot" style="width:10px;height:10px;border-radius:50%;background:${tokenVar(I.label.get(view.label)?.color)}"></i> ${esc(I.label.get(view.label)?.name)}` : 'Work items';
  const head = pageHead(title, `
    <button class="btn round ${filtering() ? 'primary' : ''}" data-act="filter-menu" title="Filter">${ic('list-filter')}</button>
    <button class="btn round" data-act="display-menu" title="Display">${ic('sliders-horizontal')}</button>
    <div class="seg desktop-only"><button class="${list ? '' : 'on'}" data-act="layout" data-v="board">${ic('columns-3', 's13')}Board</button><button class="${list ? 'on' : ''}" data-act="layout" data-v="list">${ic('list', 's13')}List</button></div>
    <button class="btn primary desktop-only" data-act="new-task">${ic('plus', 's13')}New</button>`);
  const chips = [];
  if (view.module) chips.push(['module', 'package', I.module.get(view.module)?.name]);
  if (view.label) chips.push(['label', 'tag', I.label.get(view.label)?.name]);
  view.priorities.forEach((v) => chips.push([`priority:${v}`, null, PRIORITY_NAME[v]]));
  view.kinds.forEach((v) => chips.push([`kind:${v}`, null, KIND_NAME[v]]));
  const chipbar = chips.length ? `<div class="chipbar">${chips.map(([k, icon, name]) => `<span class="filter-chip">${icon ? ic(icon, 's11') : ''}${esc(name)}<button data-act="unfilter" data-k="${k}" aria-label="Remove">${ic('x', 's11')}</button></span>`).join('')}${chips.length > 1 ? `<button class="btn small bare" data-act="unfilter" data-k="all">Clear</button>` : ''}</div>` : '';
  if (lanes.length === 0) return head + emptyState('columns-3', 'No lanes', 'Add a lane to start.');
  const tabs = !list ? `<div class="lane-tabs">${lanes.map((l, i) => `<button data-act="lane-tab" data-i="${i}">${statusIcon(l.status)}${esc(l.name)}<span class="n">${filtered(I.byLane.get(l.id) || []).length}</span></button>`).join('')}</div>` : '';
  return head + chipbar + tabs + (list ? listHTML(p, lanes) : boardHTML(p, lanes));
}

function boardHTML(p, lanes) {
  const lane = (l) => {
    const tasks = filtered(I.byLane.get(l.id) || []);
    return `<section class="lane" data-lane="${l.id}">
      <div class="lane-head">${statusIcon(l.status)}<span>${esc(l.name)}</span><span class="n">${tasks.length}</span><span class="grow"></span>
        <button class="btn bare round small" data-act="lane-menu" data-id="${l.id}" title="Lane">${ic('ellipsis', 's13')}</button>
        <button class="btn bare round small" data-act="new-task" data-lane="${l.id}" title="New work item">${ic('plus', 's13')}</button></div>
      <div class="cards" data-scroll="lane-${l.id}">${tasks.map(cardHTML).join('')}</div>
      ${l.status !== 'done' ? `<button class="lane-add" data-act="new-task" data-lane="${l.id}">${ic('plus', 's13')}New work item</button>` : ''}
    </section>`;
  };
  return `<div class="content" style="overflow:hidden"><div class="board" data-scroll="board-${p.id}">${lanes.map(lane).join('')}
    <div class="new-lane"><button class="btn bare" data-act="new-lane">${ic('plus', 's13')}New lane</button></div></div></div>`;
}

function cardHTML(t) {
  const labels = settings.showLabels ? t.label_ids.map((id) => I.label.get(id)).filter(Boolean) : [];
  const module = settings.showModule && t.module_id && I.module.get(t.module_id);
  const chips = [];
  if (settings.showPriority && t.priority !== 'none') chips.push(`<span class="chip">${prioIcon(t.priority)}</span>`);
  labels.slice(0, 2).forEach((l) => chips.push(labelChip(l)));
  if (labels.length > 2) chips.push(`<span class="chip">+${labels.length - 2}</span>`);
  if (module) chips.push(`<span class="chip">${ic('package', 's11')}<span>${esc(module.name)}</span></span>`);
  const time = timeChip(t);
  if (time) chips.push(time);
  return `<div class="card ${view.task === t.id ? 'on' : ''} ${t.status === 'done' ? 'done' : ''}" data-act="task" data-id="${t.id}" data-task="${t.id}">
    ${settings.showTaskID ? `<div class="meta">${kindIcon(t.kind)}<span>${esc(ref(t))}</span></div>` : ''}
    <div class="title">${esc(t.title)}</div>
    ${chips.length ? `<div class="chips">${chips.join('')}</div>` : ''}
    ${settings.showDueDate && t.due_date ? `<div class="chips">${dueChip(t)}</div>` : ''}
  </div>`;
}

function taskRow(t, withProject = false) {
  const labels = settings.showLabels ? t.label_ids.map((id) => I.label.get(id)).filter(Boolean) : [];
  const p = I.project.get(t.project_id);
  return `<button class="trow ${view.task === t.id ? 'on' : ''}" data-act="task" data-id="${t.id}">
    ${statusIcon(t.status)}${settings.showTaskID ? `${kindIcon(t.kind)}<span class="ref">${esc(ref(t))}</span>` : ''}
    <span class="title">${esc(t.title)}</span>
    <span class="chips">${labels.slice(0, 2).map(labelChip).join('')}${settings.showDueDate ? dueChip(t) : ''}</span>
    ${settings.showPriority ? prioIcon(t.priority) : ''}
    ${withProject && p ? `<span class="proj">${glyph(p)}${esc(p.name)}</span>` : ''}
  </button>`;
}

function listHTML(p, lanes) {
  const groups = lanes.map((l) => {
    const tasks = filtered(I.byLane.get(l.id) || []);
    return `<div class="group-head">${statusIcon(l.status)}${esc(l.name)}<span class="n">${tasks.length}</span><span style="flex:1"></span><button class="btn bare round small" data-act="new-task" data-lane="${l.id}">${ic('plus', 's13')}</button></div>
      ${tasks.map((t) => taskRow(t)).join('')}`;
  }).join('');
  return `<div class="content" data-scroll="list-${p.id}"><div class="list">${groups}</div></div>`;
}

function homeHTML() {
  const open = D.tasks.filter((t) => t.status !== 'done' && I.project.get(t.project_id) && !I.project.get(t.project_id).archived);
  const overdue = open.filter((t) => isDay(t.due_date) && daysFromToday(t.due_date) < 0).sort((a, b) => a.due_date.localeCompare(b.due_date));
  const week = open.filter((t) => isDay(t.due_date) && daysFromToday(t.due_date) >= 0 && daysFromToday(t.due_date) <= 7).sort((a, b) => a.due_date.localeCompare(b.due_date));
  const doing = open.filter((t) => t.status === 'doing');
  const doneWeek = D.tasks.filter((t) => t.status === 'done' && t.completed_at && Date.now() - t.completed_at < 7 * 86400000);
  const tile = (n, what, icon, color) => `<div class="tile"><span class="num" style="color:${n && color ? color : 'inherit'}">${n}</span><span class="what">${ic(icon, 's13')}${what}</span></div>`;
  const block = (title, icon, tasks, emptyText) => `<div class="block"><h3>${ic(icon, 's13')}${title}<span class="n">${tasks.length}</span></h3>
    <div class="box">${tasks.length ? tasks.map((t) => taskRow(t, true)).join('') : `<div class="trow" style="color:var(--text-3)">${emptyText}</div>`}</div></div>`;
  const projects = I.active.map((p) => {
    const tasks = tasksOf(p.id);
    const done = tasks.filter((t) => t.status === 'done').length;
    return `<button class="tile" data-act="space" data-id="${p.id}"><span class="what" style="color:var(--text);font-weight:600;font-size:13px">${glyph(p)}${esc(p.name)}</span>
      <span class="what">${tasks.length - done} open · ${done} done</span><div class="progress"><i style="width:${tasks.length ? (100 * done) / tasks.length : 0}%;background:${tokenVar(p.color)}"></i></div></button>`;
  }).join('');
  return `<div class="content" data-scroll="home"><div class="home">
    <h2>${greeting()}</h2><p class="sub">${new Date().toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' })}</p>
    <div class="tiles">${tile(overdue.length, 'Overdue', 'circle-alert', 'var(--red)')}${tile(week.length, 'Due this week', 'calendar')}${tile(doing.length, 'In progress', 'circle-dashed', 'var(--orange)')}${tile(doneWeek.length, 'Done this week', 'circle-check-big', 'var(--indigo)')}</div>
    ${block('Overdue', 'circle-alert', overdue, 'Nothing overdue.')}
    ${block('Due this week', 'calendar', week, 'Nothing due in the next seven days.')}
    ${block('In progress', 'circle-dashed', doing, 'Nothing in progress.')}
    ${I.active.length ? `<div class="block"><h3>${ic('layers', 's13')}Projects</h3><div class="tiles">${projects}</div></div>` : ''}
  </div></div>`;
}

function overviewHTML(p) {
  const tasks = tasksOf(p.id);
  const count = (s) => tasks.filter((t) => t.status === s).length;
  const done = count('done');
  const overdue = tasks.filter((t) => t.status !== 'done' && isDay(t.due_date) && daysFromToday(t.due_date) < 0);
  const tile = (n, what, s) => `<button class="tile" data-act="go" data-page="work"><span class="num">${n}</span><span class="what">${statusIcon(s)}${what}</span></button>`;
  const modules = modulesOf(p.id).map((m) => {
    const mt = tasks.filter((t) => t.module_id === m.id);
    const md = mt.filter((t) => t.status === 'done').length;
    return `<button class="trow" data-act="filter-module" data-id="${m.id}">${ic('package')}<span class="title">${esc(m.name)}</span><span class="progress" style="max-width:160px"><i style="width:${mt.length ? (100 * md) / mt.length : 0}%"></i></span><span class="ref" style="text-align:right">${md}/${mt.length}</span></button>`;
  }).join('');
  const doing = tasks.filter((t) => t.status === 'doing');
  return `<div class="content" data-scroll="overview"><div class="home">
    <h2 style="display:flex;align-items:center;gap:12px">${glyph(p, true)}${esc(p.name)}</h2>
    <p class="sub">${tasks.length} work items · ${tasks.length ? Math.round((100 * done) / tasks.length) : 0}% done${overdue.length ? ` · <span style="color:var(--red)">${overdue.length} overdue</span>` : ''}</p>
    <div class="tiles">${tile(count('backlog'), 'Backlog', 'backlog')}${tile(count('todo'), 'To Do', 'todo')}${tile(count('doing'), 'In Progress', 'doing')}${tile(done, 'Done', 'done')}</div>
    <div class="block"><h3>Progress</h3><div class="box" style="padding:14px"><div class="progress" style="height:8px"><i style="width:${tasks.length ? (100 * done) / tasks.length : 0}%;background:${tokenVar(p.color)}"></i></div></div></div>
    ${overdue.length ? `<div class="block"><h3>${ic('circle-alert', 's13')}Overdue<span class="n">${overdue.length}</span></h3><div class="box">${overdue.map((t) => taskRow(t)).join('')}</div></div>` : ''}
    <div class="block"><h3>${ic('circle-dashed', 's13')}In progress<span class="n">${doing.length}</span></h3><div class="box">${doing.length ? doing.map((t) => taskRow(t)).join('') : `<div class="trow" style="color:var(--text-3)">Nothing in progress.</div>`}</div></div>
    ${modules ? `<div class="block"><h3>${ic('package', 's13')}Modules</h3><div class="box">${modules}</div></div>` : ''}
  </div></div>`;
}

function modulesHTML(p) {
  const tasks = tasksOf(p.id);
  const cards = modulesOf(p.id).map((m) => {
    const mt = tasks.filter((t) => t.module_id === m.id);
    const md = mt.filter((t) => t.status === 'done').length;
    return `<div class="mod"><button class="btn bare round small menu-btn" data-act="module-menu" data-id="${m.id}">${ic('ellipsis', 's13')}</button>
      <span class="t">${ic('package')}${esc(m.name)}</span><span class="d">${esc(m.description)}</span>
      <span class="p"><span class="progress"><i style="width:${mt.length ? (100 * md) / mt.length : 0}%"></i></span>${md}/${mt.length}</span>
      <button class="btn small" data-act="filter-module" data-id="${m.id}" style="align-self:flex-start">Work items ${ic('arrow-right', 's11')}</button></div>`;
  }).join('');
  return pageHead('Modules', `${D.templates?.length ? `<button class="btn" data-act="module-from-template">${ic('layout-template', 's13')}From template</button>` : ''}<button class="btn primary" data-act="new-module">${ic('plus', 's13')}New module</button>`) +
    `<div class="content" data-scroll="modules"><div class="home" style="padding-top:6px">${cards ? `<div class="mods">${cards}</div>` : emptyState('package', 'No modules', 'A module groups work items into a larger piece of work, like an epic.')}</div></div>`;
}

function labelsHTML(p) {
  const tasks = tasksOf(p.id);
  const rows = labelsOf(p.id).map((l) => `<div class="lrow"><i class="dot" style="background:${tokenVar(l.color)}"></i><span class="name">${esc(l.name)}</span>
    <span class="n">${tasks.filter((t) => t.label_ids.includes(l.id)).length} items</span>
    <button class="btn bare round small" data-act="filter-label" data-id="${l.id}" title="Show work items">${ic('arrow-right', 's13')}</button>
    <button class="btn bare round small" data-act="label-menu" data-id="${l.id}">${ic('ellipsis', 's13')}</button></div>`).join('');
  return pageHead('Labels', `<button class="btn primary" data-act="new-label">${ic('plus', 's13')}New label</button>`) +
    `<div class="content" data-scroll="labels"><div class="home" style="padding-top:6px">${rows ? `<div class="box">${rows}</div>` : emptyState('tag', 'No labels', 'Labels mark work items across lanes, like Bug or Design.')}</div></div>`;
}

function archiveHTML(p) {
  const list = (archived || []).filter((t) => t.project_id === p.id).sort((a, b) => (b.archived_at || 0) - (a.archived_at || 0));
  const rows = list.map((t) => `<div class="trow">${kindIcon(t.kind)}<span class="ref">${esc(ref(t))}</span><span class="title">${esc(t.title)}</span>
    <span class="proj desktop-only">${when(t.archived_at)}</span>
    <button class="btn small" data-act="restore" data-id="${t.id}">${ic('archive-restore', 's13')}Restore</button>
    <button class="btn small round danger" data-act="delete-archived" data-id="${t.id}" title="Delete">${ic('trash-2', 's13')}</button></div>`).join('');
  return pageHead('Archive') + `<div class="content" data-scroll="archive"><div class="home" style="padding-top:6px">${rows ? `<div class="box">${rows}</div>` : emptyState('archive', 'Nothing archived', 'Archived work items leave the board and search, keep their history, and come back with Restore.')}</div></div>`;
}

/* ---------- Task panel ---------- */

let editingNotes = false;
function renderPanel() {
  const el = $('#panel');
  const t = view.task && I.task.get(view.task);
  el.inert = !t;
  if (!t) return;
  const lane = I.lane.get(t.lane_id);
  const module = t.module_id && I.module.get(t.module_id);
  const labels = t.label_ids.map((id) => I.label.get(id)).filter(Boolean);
  const pinned = (I.pins.get(t.project_id) || []).some((p) => p.kind === 'task' && p.item_id === t.id);
  const details = `
    <div class="props">
      <span class="k">Status</span><button class="prop" data-act="pick-lane">${statusIcon(t.status)}${esc(lane?.name)}</button>
      <span class="k">Priority</span><button class="prop ${t.priority === 'none' ? 'placeholder' : ''}" data-act="pick-priority">${prioIcon(t.priority)}${PRIORITY_NAME[t.priority]}</button>
      <span class="k">Type</span><button class="prop" data-act="pick-kind">${kindIcon(t.kind)}${KIND_NAME[t.kind]}</button>
      <span class="k">Due date</span><span class="due-row"><label class="prop ${t.due_date ? '' : 'placeholder'}">${ic('calendar', 's13')}<input type="date" value="${isDay(t.due_date) ? t.due_date : ''}" data-change="due" aria-label="Due date">${t.due_date ? `<span style="color:${dueTone(t) === 3 ? 'var(--red)' : 'var(--text-3)'};font-size:12px">${shortDay(t.due_date)}</span>` : ''}</label><button class="prop tbd ${t.due_date === TBD ? 'on' : ''}" data-act="due-tbd" title="To be decided: no date yet, but not forgotten" aria-pressed="${t.due_date === TBD}">TBD</button></span>
      <span class="k">Module</span><button class="prop ${module ? '' : 'placeholder'}" data-act="pick-module">${ic('package', 's13')}${module ? esc(module.name) : 'None'}</button>
      <span class="k">Labels</span><button class="prop ${labels.length ? '' : 'placeholder'}" data-act="pick-labels">${labels.length ? labels.map(labelChip).join('') : `${ic('tag', 's13')}None`}</button>
      ${panelTimeProps(t)}
    </div>
    <div class="formlabel" style="margin-bottom:4px">Notes</div>
    ${editingNotes
      ? `<textarea class="notes-edit" data-input="notes" data-keep="notes" placeholder="Write in Markdown: # heading, - list, - [ ] checklist, **bold**, \`code\`">${esc(t.notes)}</textarea><div class="save-hint">Saves when you pause or leave the field.</div>`
      : `<div class="notes-view md ${t.notes ? '' : 'placeholder'}" data-act="edit-notes">${t.notes ? markdown(t.notes) : 'Add notes…'}</div>`}
    ${panelTimeLog(t)}`;
  const changes = histories.get(t.id);
  const historyHTML = !changes ? `<div class="empty">Loading…</div>` : changes.length === 0 ? emptyState('history', 'No history yet', '') :
    `<div class="history">${[...changes].sort((a, b) => b.at - a.at).map(changeHTML).join('')}</div>`;
  patch(el, `
    <div class="panel-head">${kindIcon(t.kind)}<span class="ref">${esc(ref(t))}</span><span class="grow"></span>
      <button class="btn bare round ${planIds(today()).includes(t.id) ? 'today-on' : ''}" data-act="toggle-today" title="${planIds(today()).includes(t.id) ? 'On today’s plan (D)' : 'Add to today’s plan (D)'}">${ic('sun')}</button>
      <button class="btn bare round" data-act="add-to-calendar" title="Add to calendar (.ics)">${ic('calendar-plus')}</button>
      <button class="btn bare round" data-act="task-menu" title="More">${ic('ellipsis')}</button>
      <button class="btn bare round" data-act="close-panel" title="Close (Esc)">${ic(phone() ? 'chevron-down' : 'x')}</button></div>
    <div class="panel-body" data-scroll="panel-${t.id}">
      <textarea class="title-input" rows="1" data-input="title" data-keep="title" aria-label="Title">${esc(t.title)}</textarea>
      ${pinned ? `<div style="color:var(--text-3);font-size:11.5px;display:flex;gap:5px;align-items:center;margin-top:2px">${ic('pin', 's11')}Pinned</div>` : ''}
      <div class="tabs"><button class="${view.panelTab === 'details' ? 'on' : ''}" data-act="panel-tab" data-v="details">Details</button><button class="${view.panelTab === 'history' ? 'on' : ''}" data-act="panel-tab" data-v="history">History</button></div>
      ${view.panelTab === 'history' ? historyHTML : details}
    </div>`);
  autosize($('.title-input', el));
  autosize($('.notes-edit', el));
}

function changeHTML(c) {
  const icons = { created: 'circle-plus', title: 'type', notes: 'text-align-start', status: 'columns-3', type: 'square-check', priority: 'sliders-horizontal', 'due date': 'calendar', module: 'package', labels: 'tag', cycle: 'history', archived: 'archive' };
  const name = c.field === 'created' ? 'Created' : c.field[0].toUpperCase() + c.field.slice(1);
  const clip = (s) => (s.length > 160 ? s.slice(0, 160) + '…' : s);
  let vals = '';
  if (c.field === 'created') vals = c.new_value ? `in ${esc(c.new_value)}` : '';
  else if (c.field === 'notes') vals = c.new_value ? esc(clip(c.new_value)) : '<s>removed</s>';
  else vals = `${c.old_value ? `<s>${esc(clip(c.old_value))}</s> → ` : ''}${c.new_value ? esc(clip(c.new_value)) : 'None'}`;
  return `<div class="change">${ic(icons[c.field] || 'pencil')}<div><div class="what">${esc(name)}</div><div class="vals">${vals}</div><div class="when">${when(c.at)}</div></div></div>`;
}

function autosize(el) {
  if (!el) return;
  el.style.height = 'auto';
  el.style.height = el.scrollHeight + 'px';
}

/* ---------- Markdown, for notes ---------- */

function inline(s) {
  const codes = [];
  s = s.replace(/`([^`]+)`/g, (_, c) => { codes.push(c); return `\u0000${codes.length - 1}\u0000`; });
  s = esc(s)
    .replace(/\*\*(.+?)\*\*/g, '<strong>$1</strong>')
    .replace(/(^|[^*\w])\*(?!\s)(.+?)\*(?!\w)/g, '$1<em>$2</em>')
    .replace(/(^|[^_\w])_(?!\s)(.+?)_(?!\w)/g, '$1<em>$2</em>')
    .replace(/~~(.+?)~~/g, '<s>$1</s>')
    .replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+|mailto:[^\s)]+)\)/g, '<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>')
    .replace(/(^|\s)(https?:\/\/[^\s<]+)/g, '$1<a href="$2" target="_blank" rel="noopener noreferrer">$2</a>');
  return s.replace(/\u0000(\d+)\u0000/g, (_, i) => `<code>${esc(codes[i])}</code>`);
}

function markdown(text) {
  const lines = text.split('\n');
  const out = [];
  let list = null; // 'ul' | 'ol' | 'check'
  const close = () => { if (list) { out.push(list === 'ol' ? '</ol>' : '</ul>'); list = null; } };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    let m;
    if ((m = line.match(/^```\s*([\w+-]*)/))) {
      close();
      const lang = m[1];
      const body = [];
      while (++i < lines.length && !lines[i].startsWith('```')) body.push(lines[i]);
      out.push(`<pre>${lang ? `<span class="lang">${esc(lang)}</span>` : ''}<code>${esc(body.join('\n'))}</code></pre>`);
    } else if ((m = line.match(/^(#{1,3})\s+(.*)/))) {
      close(); out.push(`<h${m[1].length}>${inline(m[2])}</h${m[1].length}>`);
    } else if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
      close(); out.push('<hr>');
    } else if ((m = line.match(/^\s*[-*+]\s+\[( |x|X)\]\s?(.*)/))) {
      if (list !== 'check') { close(); out.push('<ul class="check">'); list = 'check'; }
      const done = m[1] !== ' ';
      out.push(`<li class="${done ? 'checked' : ''}"><input type="checkbox" ${done ? 'checked' : ''} data-act="check" data-line="${i}"><span>${inline(m[2])}</span></li>`);
    } else if ((m = line.match(/^\s*[-*+]\s+(.*)/))) {
      if (list !== 'ul') { close(); out.push('<ul>'); list = 'ul'; }
      out.push(`<li>${inline(m[1])}</li>`);
    } else if ((m = line.match(/^\s*\d+[.)]\s+(.*)/))) {
      if (list !== 'ol') { close(); out.push('<ol>'); list = 'ol'; }
      out.push(`<li>${inline(m[1])}</li>`);
    } else if ((m = line.match(/^>\s?(.*)/))) {
      close(); out.push(`<blockquote>${inline(m[1])}</blockquote>`);
    } else if (line.trim() === '') {
      close();
    } else {
      close(); out.push(`<p>${inline(line)}</p>`);
    }
  }
  close();
  return out.join('');
}

// The export preview: the notes renderer, plus what exports add — front matter, deeper headings,
// tables, and the work plan's card blocks (HTML the core made, every value in it escaped there).
function exportPreview(text) {
  const lines = text.split('\n');
  const out = [];
  let i = 0, chunk = [];
  const flush = () => { if (chunk.length) out.push(markdown(chunk.join('\n'))); chunk = []; };
  if (lines[0] === '---') {
    const end = lines.indexOf('---', 1);
    if (end > 0) {
      out.push(`<div class="md-props">${lines.slice(1, end).map((l) => { const k = l.indexOf(':'); return `<div><span>${esc(l.slice(0, k))}</span>${esc(l.slice(k + 1).trim())}</div>`; }).join('')}</div>`);
      i = end + 1;
    }
  }
  for (; i < lines.length; i++) {
    const line = lines[i];
    let m;
    if (line.startsWith('<div class="openboard-work-plan"')) {
      flush();
      const block = [line];
      while (++i < lines.length && lines[i] !== '</div>') block.push(lines[i]);
      out.push(block.join('') + '</div>');
    } else if (line.startsWith('|') && lines[i + 1]?.startsWith('|---')) {
      flush();
      const cells = (l) => l.slice(1, -1).split(/(?<!\\)\|/).map((c) => inline(c.trim().replace(/\\\|/g, '|')));
      const head = cells(line);
      const rows = [];
      i += 2;
      while (i < lines.length && lines[i].startsWith('|')) rows.push(cells(lines[i++]));
      i--;
      out.push(`<table><tr>${head.map((h) => `<th>${h}</th>`).join('')}</tr>${rows.map((r) => `<tr>${r.map((c) => `<td>${c}</td>`).join('')}</tr>`).join('')}</table>`);
    } else if ((m = line.match(/^(#{4,6})\s+(.*)/))) {
      flush();
      out.push(`<h${m[1].length}>${inline(m[2])}</h${m[1].length}>`);
    } else {
      chunk.push(line);
    }
  }
  flush();
  return out.join('');
}

/* ================= Menus ================= */

let menuItems = [], lastMenuAt = { x: 100, y: 100 };
function openMenu(anchor, items, { keepOpen = false } = {}) {
  menuItems = items;
  const host = $('#menu');
  const sheet = phone();
  host.innerHTML = `<div class="menu-backdrop ${sheet ? 'dim' : ''}" data-act="close-menu"></div><div class="menu ${sheet ? 'sheetlike' : ''}" role="menu">${items.map((it, i) => {
    if (it === '-') return '<div class="msep"></div>';
    if (it.head) return `<div class="mhead">${esc(it.head)}</div>`;
    return `<button class="mi ${it.danger ? 'danger' : ''}" data-act="menu-item" data-i="${i}" role="menuitem">${it.html || (it.icon ? ic(it.icon) : '')}<span class="lbl">${esc(it.label)}</span>${it.sub ? `<span class="sub">${esc(it.sub)}</span>` : ''}${it.checked ? `<span class="check">${ic('check', 's13')}</span>` : ''}</button>`;
  }).join('')}</div>`;
  host.dataset.keep = keepOpen ? '1' : '';
  const menu = $('.menu', host);
  if (!sheet) {
    if (anchor instanceof Element && !anchor.isConnected) anchor = lastMenuAt;
    lastMenuAt = anchor instanceof Element ? anchor.getBoundingClientRect() : anchor;
    const r = anchor instanceof Element ? anchor.getBoundingClientRect() : { left: anchor.x, right: anchor.x, top: anchor.y, bottom: anchor.y };
    const w = menu.offsetWidth, h = menu.offsetHeight;
    let left = Math.min(r.left, innerWidth - w - 8);
    let top = r.bottom + 4;
    if (top + h > innerHeight - 8) top = Math.max(8, r.top - h - 4);
    menu.style.left = Math.max(8, left) + 'px';
    menu.style.top = top + 'px';
  }
}
function closeMenu() { $('#menu').innerHTML = ''; menuItems = []; }

const choice = (label, checked, act, extra = {}) => ({ label, checked, act, ...extra });

/* ================= Overlays (sheets) ================= */

function openOverlay(kind, data = {}) {
  closeMenu();
  overlay = { kind, ...data };
  view.recording = null;
  if (kind === 'settings') loadReminders();
  view.drawer = false;
  render();
  setTimeout(() => $('#overlay [autofocus]')?.focus(), 30);
}
function closeOverlay() {
  if (overlay?.kind === 'theme') saveTheme();
  const resolve = overlay?.resolve;
  overlay = null;
  $('#overlay').innerHTML = '';
  resolve?.(null);
  render();
}

function renderOverlay() {
  const host = $('#overlay');
  if (!overlay) { host.innerHTML = ''; return; }
  const html = {
    search: searchHTML, 'new-task': newTaskHTML, project: projectSheetHTML, theme: themeHTML, settings: settingsHTML,
    ask: askHTML, projects: projectsHTML, access: accessHTML, share: shareHTML, templates: templatesHTML, markdown: markdownHTML, review: reviewHTML, calexp: calendarExportHTML, event: eventHTML,
  }[overlay.kind]?.();
  if (html == null) return;
  const existing = $('.scrim', host);
  if (existing && existing.dataset.kind === overlay.kind) {
    patch(existing, html);
  } else {
    host.innerHTML = `<div class="scrim" data-kind="${overlay.kind}" data-act="scrim">${html}</div>`;
  }
}

/* ---------- Search and commands ---------- */

function commands() {
  const p = project();
  const list = [
    { label: 'New work item', icon: 'plus', sub: 'N', run: () => newTask() },
    { label: 'New project', icon: 'folder', run: () => openProjectSheet() },
    { label: 'Templates', icon: 'layout-template', run: () => openOverlay('templates') },
    p && { label: `Save ${p.name} as a template`, icon: 'layout-template', run: () => saveBoardTemplate(p) },
    { label: 'Home', icon: 'house', sub: 'Alt 0', run: () => go('home') },
    { label: 'Today', icon: 'sun', sub: 'T', run: () => { view.todayOffset = 0; go('today'); } },
    { label: 'Weekly review', icon: 'history', run: () => openReview(0) },
    { label: 'Calendar, all projects', icon: 'calendar', sub: 'L', run: () => go('calendar-all') },
    p && { label: `${p.name} calendar`, icon: 'calendar', run: () => go('calendar') },
    p && { label: `${p.name} timesheet`, icon: 'clock', run: () => go('time') },
    view.task && I.task.get(view.task) && { label: isTiming(view.task) ? 'Stop the timer' : `Start a timer on ${ref(I.task.get(view.task))}`, icon: isTiming(view.task) ? 'square' : 'play', sub: '.', run: () => toggleTimer(view.task) },
    view.task && I.task.get(view.task) && { label: `Add ${ref(I.task.get(view.task))} to a calendar (.ics)`, icon: 'calendar-plus', run: () => openEvent(view.task) },
    !view.task && I.running && { label: 'Stop the timer', icon: 'square', sub: '.', run: () => stopTimer() },
    (view.page === 'calendar' || view.page === 'calendar-all') && { label: 'Export the calendar month', icon: 'download', run: () => openCalendarExport() },
    { label: 'Undo', icon: 'undo-2', sub: keysText('undo'), run: () => undo(false) },
    p && { label: 'Edit project theme', icon: 'palette', run: () => openTheme() },
    { label: settings.workLayout === 'list' ? 'Show as board' : 'Show as list', icon: settings.workLayout === 'list' ? 'columns-3' : 'list', run: () => { setSetting('workLayout', settings.workLayout === 'list' ? 'board' : 'list'); go('work'); } },
    { label: isDark() ? 'Light appearance' : 'Dark appearance', icon: isDark() ? 'sun' : 'moon', run: () => setSetting('appearance', isDark() ? 'light' : 'dark') },
    { label: settings.sidebarVisible ? 'Hide sidebar' : 'Show sidebar', icon: 'panel-left', sub: keysText('sidebar'), run: () => setSetting('sidebarVisible', !settings.sidebarVisible) },
    { label: 'Export everything', icon: 'download', run: () => exportData() },
    p && { label: `Share ${p.name} (read-only link)`, icon: 'link', run: () => openShare(p) },
    p && { label: `Export ${p.name}`, icon: 'download', run: () => exportData(p) },
    p && { label: `Export ${p.name} as Markdown`, icon: 'file-text', run: () => openMarkdown(p) },
    { label: 'Import…', icon: 'upload', run: () => importData() },
    { label: 'Settings', icon: 'settings', sub: keysText('settings'), run: () => openOverlay('settings') },
  ];
  return list.filter(Boolean);
}

function searchHTML() {
  const q = overlay.query || '';
  const r = overlay.results;
  const items = [];
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  const cmds = commands().filter((c) => words.every((w) => c.label.toLowerCase().includes(w)));
  if (r && q) {
    r.tasks.forEach((t) => items.push({ html: `${kindIcon(t.kind)}`, label: t.title, sub: ref(t), run: () => openTask(t.id) }));
    r.projects.forEach((p) => items.push({ html: glyph(p), label: p.name, sub: 'Project', run: () => openSpace(p.id) }));
    r.modules.forEach((m) => items.push({ icon: 'package', label: m.name, sub: I.project.get(m.project_id)?.name, run: () => { view.project = m.project_id; filterModule(m.id); } }));
  }
  if (!q) I.active.forEach((p) => items.push({ html: glyph(p), label: p.name, sub: 'Project', run: () => openSpace(p.id) }));
  cmds.forEach((c) => items.push(c));
  overlay.items = items;
  const hl = Math.min(overlay.hl || 0, items.length - 1);
  return `<div class="sheet palette" role="dialog" aria-label="Search">
    <div class="search-line">${ic('search', 's17')}<input autofocus placeholder="Search work items, projects, modules, or commands" value="${esc(q)}" data-input="search" data-keep="search" enterkeyhint="go" autocomplete="off" autocapitalize="off" spellcheck="false">
      <button class="btn bare small phone-only" data-act="close-overlay">Cancel</button></div>
    <div class="results">${items.length ? items.map((it, i) => `<button class="mi ${i === hl ? 'hl' : ''}" data-act="search-pick" data-i="${i}">${it.html || ic(it.icon || 'command')}<span class="lbl">${esc(it.label)}</span>${it.sub ? `<span class="sub">${esc(it.sub)}</span>` : ''}</button>`).join('') : `<div class="empty">No results for “${esc(q)}”</div>`}</div>
  </div>`;
}

let searchTimer = 0;
function searchInput(value) {
  overlay.query = value;
  overlay.hl = 0;
  clearTimeout(searchTimer);
  const q = value.trim();
  if (!q) { overlay.results = null; renderSearchResults(); return; }
  searchTimer = setTimeout(async () => {
    try {
      const results = await api('search', { query: q, limit: 30 });
      if (overlay?.kind === 'search' && overlay.query.trim() === q) { overlay.results = results; renderSearchResults(); }
    } catch { /* toast shown */ }
  }, 110);
  renderSearchResults();
}
function renderSearchResults() { renderOverlay(); }

/* ---------- New work item ---------- */

function newTask(laneId) {
  const p = project();
  if (!p) return openProjectSheet();
  const lanes = lanesOf(p.id);
  const lane = (laneId && I.lane.get(laneId)) || lanes.find((l) => l.status === 'todo') || lanes[0];
  openOverlay('new-task', { draft: { lane_id: lane?.id, title: '', notes: '', priority: 'none', kind: 'task', due_date: '', module_id: view.module || '', label_ids: view.label ? [view.label] : [] } });
}

function newTaskHTML() {
  const d = overlay.draft;
  const p = project();
  const lane = I.lane.get(d.lane_id);
  const module = d.module_id && I.module.get(d.module_id);
  const labels = d.label_ids.map((id) => I.label.get(id)).filter(Boolean);
  return `<div class="sheet wide" role="dialog" aria-label="New work item">
    <div class="sheet-head"><span style="display:flex;align-items:center;gap:6px;color:var(--text-2);font-weight:500">${glyph(p)}${esc(p.key)} ›</span><h2>New work item</h2><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="sheet-body">
      <input class="big-title" autofocus placeholder="Title" value="${esc(d.title)}" data-input="draft-title" data-keep="draft-title" enterkeyhint="done">
      <textarea class="field" placeholder="Notes (Markdown)" data-input="draft-notes" data-keep="draft-notes" rows="4">${esc(d.notes)}</textarea>
      <div class="chiprow">
        <button class="btn small" data-act="draft-lane">${statusIcon(lane?.status)}${esc(lane?.name)}</button>
        <button class="btn small" data-act="draft-priority">${prioIcon(d.priority)}${PRIORITY_NAME[d.priority]}</button>
        <button class="btn small" data-act="draft-kind">${kindIcon(d.kind, 14)}${KIND_NAME[d.kind]}</button>
        <label class="btn small">${ic('calendar', 's13')}<input type="date" value="${isDay(d.due_date) ? d.due_date : ''}" data-change="draft-due" style="border:0;background:none;outline:none;max-width:130px" aria-label="Due date"></label>
        <button class="btn small ${d.due_date === TBD ? 'on' : ''}" data-act="draft-tbd" aria-pressed="${d.due_date === TBD}" title="Due date to be decided">TBD</button>
        <button class="btn small" data-act="draft-module">${ic('package', 's13')}${module ? esc(module.name) : 'Module'}</button>
        <button class="btn small" data-act="draft-labels">${labels.length ? labels.map((l) => `<i class="dot" style="width:7px;height:7px;border-radius:50%;background:${tokenVar(l.color)}"></i>${esc(l.name)}`).join(' ') : `${ic('tag', 's13')}Labels`}</button>
      </div>
    </div>
    <div class="sheet-foot"><span class="hint desktop-only">${MOD}Enter to create</span><span class="grow"></span>
      <button class="btn" data-act="close-overlay">Cancel</button><button class="btn primary" data-act="create-task">Create</button></div>
  </div>`;
}

async function createTask() {
  const d = overlay.draft;
  if (!d.title.trim()) { toast('Give it a title.', true); $('.big-title')?.focus(); return; }
  const created = await api('create_task', { ...d, title: d.title.trim(), at_top: settings.newTaskPosition === 'top', due_date: d.due_date || null, module_id: d.module_id || null }).catch(() => null);
  if (!created) return;
  pushUndo({ label: 'new work item', tasks: [{ id: created.id, task: null, index: 0 }], plans: [] });
  overlay = null;
  $('#overlay').innerHTML = '';
  toast(`Created ${I.project.get(created.project_id)?.key}-${created.number}`);
  await load();
}

/* ---------- Project sheet (new or edit) ---------- */

function suggestedKey(name) {
  const words = name.split(/[^A-Za-z0-9]+/).filter(Boolean);
  const raw = words.length === 0 ? '' : words.length === 1 ? words[0].slice(0, 3) : words.map((w) => w[0]).join('');
  const key = raw.toUpperCase().slice(0, 5);
  return /^[A-Z]/.test(key) ? key : 'PRJ';
}

function openProjectSheet(p, template = '') {
  openOverlay('project', {
    editing: p?.id || null,
    draft: p ? { name: p.name, key: p.key, icon: p.icon, color: p.color } : { name: '', key: '', icon: 'folder.fill', color: TOKENS[I.active.length % 8], keyEdited: false, template: template || '' },
  });
}

function projectSheetHTML() {
  const d = overlay.draft;
  const icons = Object.keys(PROJECT_ICONS);
  const emoji = d.icon && !/^[\x00-\x7F]/.test(d.icon);
  const preview = { icon: d.icon, color: d.color };
  return `<div class="sheet" role="dialog" aria-label="Project">
    <div class="sheet-head">${glyph(preview, true)}<h2>${overlay.editing ? 'Project' : 'New project'}</h2><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="sheet-body">
      <div class="formrow"><label>Name</label><input class="field" autofocus placeholder="Personal Website" value="${esc(d.name)}" data-input="proj-name" data-keep="proj-name"></div>
      <div class="formrow"><label>Key, for work item ids like ${esc((d.key || suggestedKey(d.name || 'Web')) + '-12')}</label><input class="field" maxlength="5" placeholder="${esc(suggestedKey(d.name || 'Web'))}" value="${esc(d.key)}" data-input="proj-key" data-keep="proj-key" autocapitalize="characters" style="text-transform:uppercase"></div>
      ${!overlay.editing && boardTemplates().length ? `<div class="formrow"><label>Start from</label><div class="chips-pick">
        <button class="btn small ${!d.template ? 'primary' : ''}" data-act="proj-template" data-v="">Blank board</button>
        ${boardTemplates().map((t) => `<button class="btn small ${d.template === t.id ? 'primary' : ''}" data-act="proj-template" data-v="${t.id}">${ic('layout-template', 's13')}${esc(t.name)}</button>`).join('')}</div></div>` : ''}
      ${d.template ? `<p class="hint" style="margin:0">${esc(templateSummary(D.templates.find((t) => t.id === d.template)))}. Work in progress and done items start again in To Do; due dates aren’t kept.</p>` : `
      <div class="formrow"><label>Color</label><div class="swatches">${TOKENS.map((t) => `<button class="swatch ${d.color === t ? 'on' : ''}" style="background:${tokenVar(t)}" data-act="proj-color" data-v="${t}" title="${t}"></button>`).join('')}</div></div>
      <div class="formrow"><label>Icon</label>
        <div class="icon-grid">${icons.map((sf) => `<button class="${d.icon === sf || (d.icon + '.fill') === sf ? 'on' : ''}" data-act="proj-icon" data-v="${sf}" title="${sf}"><i class="ic s17" style="--i:url(/icons/project/${PROJECT_ICONS[sf]}.svg)"></i></button>`).join('')}</div>
        <div class="icon-grid" style="max-height:none">${EMOJI.map((e) => `<button class="${d.icon === e ? 'on' : ''}" data-act="proj-icon" data-v="${e}">${e}</button>`).join('')}</div>
        <input class="field" placeholder="Or type any emoji" value="${emoji && !EMOJI.includes(d.icon) ? esc(d.icon) : ''}" data-input="proj-emoji" data-keep="proj-emoji" style="max-width:220px">
      </div>`}
    </div>
    <div class="sheet-foot"><span class="grow"></span><button class="btn" data-act="close-overlay">Cancel</button><button class="btn primary" data-act="save-project">${overlay.editing ? 'Save' : 'Create'}</button></div>
  </div>`;
}

async function saveProject() {
  const d = overlay.draft;
  if (!d.name.trim()) { toast('Give the project a name.', true); return; }
  const args = { name: d.name.trim(), key: d.key.trim().toUpperCase(), icon: d.icon, color: d.color };
  const editing = overlay.editing;
  const result = editing ? await api('update_project', { id: editing, ...args }).catch(() => null)
    : d.template ? await api('create_project_from_template', { template_id: d.template, name: args.name, key: args.key }).catch(() => null)
    : await api('create_project', args).catch(() => null);
  if (!result) return;
  overlay = null;
  $('#overlay').innerHTML = '';
  view.project = result.id;
  if (!editing) { view.page = 'work'; view.task = null; }
  saveView();
  await load();
}

/* ---------- Theme editor ---------- */

function openTheme() {
  const p = project();
  if (!p) return;
  openOverlay('theme', { original: JSON.stringify([p.theme_colors, p.theme_mode, p.theme_intensity, p.theme_grain]) });
}

function themeHTML() {
  const p = project();
  const colors = p.theme_colors.length ? p.theme_colors : [TOKEN_HEX[p.color] || TOKEN_HEX.indigo];
  const presets = [['#8B7CF6', '#D98CE0'], ['#FF9500', '#FF2D55'], ['#30B0C7', '#34C759'], ['#007AFF', '#5856D6', '#AF52DE'], ['#FFCC00', '#FF9500'], ['#8E8E93'], ['#1C1C1E', '#3A3A3C']];
  return `<div class="sheet" role="dialog" aria-label="Theme">
    <div class="sheet-head">${ic('palette')}<h2>${esc(p.name)} theme</h2><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="sheet-body">
      <div class="formrow"><label>Presets</label><div class="swatches">${presets.map((c, i) => `<button class="swatch" style="width:34px;height:34px;background:linear-gradient(135deg, ${c.join(',')}${c.length === 1 ? ',' + c[0] : ''})" data-act="theme-preset" data-i="${i}"></button>`).join('')}</div></div>
      <div class="formrow"><label>Colors</label><div class="formline">
        <div class="seg">${[1, 2, 3].map((n) => `<button class="${colors.length === n ? 'on' : ''}" data-act="theme-count" data-v="${n}">${n}</button>`).join('')}</div>
        ${colors.map((c, i) => `<input type="color" value="${c.toLowerCase()}" data-input="theme-color" data-i="${i}" aria-label="Color ${i + 1}">`).join('')}
      </div></div>
      <div class="formrow"><label>Sidebar</label><div class="seg">${['auto', 'light', 'dark'].map((m) => `<button class="${p.theme_mode === m ? 'on' : ''}" data-act="theme-mode" data-v="${m}">${ic({ auto: 'contrast', light: 'sun', dark: 'moon' }[m], 's13')}${m[0].toUpperCase() + m.slice(1)}</button>`).join('')}</div></div>
      <div class="formrow"><label>Intensity</label><input type="range" min="0" max="100" value="${p.theme_intensity}" data-input="theme-intensity"></div>
      <div class="formrow"><label>Grain</label><input type="range" min="0" max="100" value="${p.theme_grain}" data-input="theme-grain"></div>
    </div>
    <div class="sheet-foot"><span class="hint">Changes show as you make them and save when you close.</span><span class="grow"></span><button class="btn primary" data-act="close-overlay">Done</button></div>
  </div>`;
}

function saveTheme() {
  const p = project();
  if (!p) return;
  if (JSON.stringify([p.theme_colors, p.theme_mode, p.theme_intensity, p.theme_grain]) === overlay.original) return;
  send('update_project', { id: p.id, theme_colors: p.theme_colors, theme_mode: p.theme_mode, theme_intensity: Number(p.theme_intensity), theme_grain: Number(p.theme_grain) });
}

/* ---------- Settings ---------- */

function settingsHTML() {
  const seg = (key, options) => `<div class="seg">${options.map(([v, label]) => `<button class="${settings[key] === v ? 'on' : ''}" data-act="set" data-k="${key}" data-v="${v}">${label}</button>`).join('')}</div>`;
  const toggle = (key, label) => `<div class="formline"><span class="k">${label}</span><input type="checkbox" class="switch" ${settings[key] ? 'checked' : ''} data-change="toggle" data-k="${key}"></div>`;
  return `<div class="sheet" role="dialog" aria-label="Settings">
    <div class="sheet-head">${ic('settings')}<h2>Settings</h2><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="sheet-body">
      <div class="settings-title">Appearance</div>
      <div class="settings-group">
        <div class="formline"><span class="k">Appearance</span>${seg('appearance', [['system', 'System'], ['light', 'Light'], ['dark', 'Dark']])}</div>
        <div class="formline"><span class="k">Accent</span><div class="swatches">${Object.entries(ACCENTS).map(([k, c]) => `<button class="swatch ${settings.accent === k ? 'on' : ''}" style="background:${c};width:20px;height:20px" data-act="set" data-k="accent" data-v="${k}" title="${k}"></button>`).join('')}</div></div>
        <div class="formline"><span class="k">Project colors tint</span>${seg('themeTint', [['all', 'All'], ['sidebar', 'Sidebar'], ['off', 'Off']])}</div>
        <div class="formline"><span class="k">Cards</span>${seg('cardStyle', [['glass', 'Glass'], ['solid', 'Solid']])}</div>
        ${toggle('pageFrame', 'Page frame')}
      </div>
      <div class="settings-title">Work items</div>
      <div class="settings-group">
        <div class="formline"><span class="k">Layout</span>${seg('workLayout', [['board', 'Board'], ['list', 'List']])}</div>
        <div class="formline"><span class="k">Density</span>${seg('cardDensity', [['comfortable', 'Comfortable'], ['compact', 'Compact']])}</div>
        <div class="formline"><span class="k">New items go</span>${seg('newTaskPosition', [['top', 'On top'], ['bottom', 'At the bottom']])}</div>
        ${toggle('showTaskID', 'Show id and type')}${toggle('showPriority', 'Show priority')}${toggle('showDueDate', 'Show due date')}${toggle('showLabels', 'Show labels')}${toggle('showModule', 'Show module')}
        ${toggle('confirmDeletes', 'Ask before deleting')}
      </div>
      ${remindersHTML()}
      ${shortcutsHTML()}
      <div class="settings-title">Data</div>
      <div class="settings-group">
        <div class="formline"><span class="k">Everything, as JSON</span><button class="btn small" data-act="export">${ic('download', 's13')}Export</button></div>
        <div class="formline"><span class="k">From an OpenBoard file</span><button class="btn small" data-act="import">${ic('upload', 's13')}Import</button></div>
      </div>
      ${session.token_required ? `<div class="settings-title">Sign-in</div>
      <div class="settings-group">
        <div class="formline"><span class="k">${session.user ? `Signed in as <b>${esc(session.user)}</b>` : session.via === 'token' ? 'Signed in with the access token' : 'Signed in'}</span>
          <button class="btn small" data-act="open-access">${ic('shield-check', 's13')}${session.has_login ? 'Security…' : 'Create login…'}</button>
          ${session.via === 'session' || session.via === 'token' ? `<button class="btn small danger" data-act="logout">${ic('log-out', 's13')}Sign out</button>` : ''}</div>
      </div>` : ''}
      <div class="settings-title">This device</div>
      <div class="settings-group">
        <div class="formline"><span class="k" style="color:var(--text-2);font-size:12px">These settings are kept in this browser. Your work items live on the server and are the same everywhere.</span></div>
        <div class="formline"><span class="k" style="color:var(--text-3);font-size:11.5px">OpenBoard server ${esc(session.version || '')}</span></div>
      </div>
    </div>
  </div>`;
}

/* ---------- Sign-in and security ---------- */

const ago = (seconds) => {
  const d = Math.max(0, Date.now() / 1000 - seconds);
  if (d < 90) return 'just now';
  if (d < 3600) return `${Math.round(d / 60)} minutes ago`;
  if (d < 86400 * 2) return `${Math.round(d / 3600)} hours ago`;
  return new Date(seconds * 1000).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' });
};

async function account(op, args = {}) {
  const response = await postJSON('/api/account', { op, ...args }).catch(() => null);
  const body = await response?.json().catch(() => ({})) || { error: 'The server can’t be reached.' };
  if (!response?.ok) { toast(body.error || 'That didn’t work.', true); throw new Error(body.error); }
  return body;
}
async function openAccess() {
  openOverlay('access', { data: null, f: {}, step: null, made: null });
  refreshAccess();
}
async function refreshAccess() {
  const data = await account('summary').catch(() => null);
  const members = data?.admin ? await account('members').catch(() => null) : null;
  if (overlay?.kind === 'access') { overlay.data = data; overlay.members = members?.members || null; renderOverlay(); }
}
const inviteURL = (link) => `${location.origin}/#invite=${link}`;
// The admin's list of co-workers' accounts: invite by link, a new link (to join, or a new
// password), turn off and on. Each account's data is its own; the admin doesn't see it.
function membersHTML(a) {
  const list = a.members || [];
  const row = (m) => {
    const state = m.disabled ? 'Turned off' : !m.joined ? (m.invite_open ? `Invited, link works until ${shortDay(new Date(m.invite_expires * 1000).toISOString().slice(0, 10))}` : 'Invite expired') : `${m.two_step ? 'Two-step on · ' : ''}${m.seen ? `last used ${ago(m.seen)}` : 'not used yet'}`;
    return `<div class="formline"><span class="k">${ic(m.disabled ? 'ban' : 'smile', 's13')} ${esc(m.name || m.label)}${m.name && m.name !== m.label ? ` <span class="hint">(${esc(m.label)})</span>` : ''}<br><span class="hint">${state}</span></span>
      <span class="acc-buttons">${m.disabled ? '' : `<button class="btn small" data-act="mem-link" data-id="${m.id}" title="${m.joined ? 'A link to choose a new password' : 'A new invite link'}">${ic('link', 's13')}${m.joined ? 'Reset link' : 'New link'}</button>`}
      <button class="btn small ${m.disabled ? '' : 'danger'}" data-act="mem-disable" data-id="${m.id}" data-v="${m.disabled ? '' : '1'}">${m.disabled ? 'Turn on' : 'Turn off'}</button></span></div>`;
  };
  return `<div class="settings-title">Accounts</div>
    <div class="settings-group">
      <div class="formline"><span class="k hint">Invite co-workers to their own OpenBoard on this server: their own projects, login, two-step sign-in, app tokens, share links and reminders. You don’t see their work, and they don’t see yours.</span></div>
      ${a.invited ? `<div class="formline acc-form"><span class="hint">Send <b>${esc(a.invited.label)}</b> this link${a.invited.reset ? ' to choose a new password' : ''}. It works once, for ${7} days.</span>
        <div style="display:flex;gap:6px"><input class="field" readonly value="${esc(inviteURL(a.invited.link))}" style="font-family:"JetBrains Mono", monospace;font-size:12px" data-keep="mem-link"><button class="btn small" data-act="mem-copy">${ic('copy', 's13')}Copy</button></div></div>` : ''}
      ${list.map(row).join('')}
      <div class="formline"><span class="k"></span><button class="btn small" data-act="mem-invite">${ic('plus', 's13')}Invite someone…</button></div>
    </div>`;
}

function accessHTML() {
  const a = overlay, d = a.data;
  const input = (k, placeholder, type = 'password', auto = 'off', extra = '') => `<input class="field" type="${type}" placeholder="${placeholder}" value="${esc(a.f[k] || '')}" data-input="acc" data-k="${k}" data-keep="acc-${k}" autocomplete="${auto}" autocapitalize="off" spellcheck="false" ${extra}>`;
  let body;
  if (!d) body = '<p class="hint" style="margin:0">Loading…</p>';
  else if (!d.name) {
    body = `<p style="margin:0;color:var(--text-2)">Sign in with a user name and password instead of the access token. The access token keeps working for apps and for resetting a forgotten password.</p>
      <div class="formrow"><label>User name</label>${input('name', 'User name', 'text', 'username')}</div>
      <div class="formrow"><label>Password (10 characters or more)</label>${input('new', 'New password', 'password', 'new-password')}</div>
      <div class="formrow"><label>Password again</label>${input('again', 'New password again', 'password', 'new-password')}</div>
      <div><button class="btn primary" data-act="acc-create">Create login</button></div>`;
  } else {
    const step = a.step;
    body = `
      <div class="settings-title">Login</div>
      <div class="settings-group">
        <div class="formline"><span class="k">User name</span><span style="color:var(--text-2)">${esc(d.name)}</span><button class="btn small" data-act="acc-rename">${ic('pencil', 's13')}Change</button></div>
        ${a.f.pw ? `<div class="formline acc-form">${input('current', 'Current password', 'password', 'current-password', 'autofocus')}${input('new', 'New password', 'password', 'new-password')}${input('again', 'New password again', 'password', 'new-password')}
          <div class="acc-buttons"><button class="btn small" data-act="acc-pw" data-v="">Cancel</button><button class="btn small primary" data-act="acc-change-pw">Change password</button></div>
          <span class="hint">Every other browser is signed out.</span></div>`
        : `<div class="formline"><span class="k">Password</span><button class="btn small" data-act="acc-pw" data-v="1">${ic('key-round', 's13')}Change…</button></div>`}
      </div>
      <div class="settings-title">Two-step sign-in</div>
      <div class="settings-group">
        ${d.two_step
          ? (a.f.off ? `<div class="formline acc-form"><span class="hint">Enter your password to turn two-step sign-in off.</span>${input('password', 'Password', 'password', 'current-password', 'autofocus')}
              <div class="acc-buttons"><button class="btn small" data-act="acc-off" data-v="">Cancel</button><button class="btn small danger" data-act="acc-two-step-off">Turn off</button></div></div>`
            : `<div class="formline"><span class="k">${ic('shield-check', 's13')} On: signing in also asks for a code from your authenticator app</span><button class="btn small" data-act="acc-off" data-v="1">Turn off…</button></div>`)
          : step
            ? `<div class="formline acc-form"><span class="hint">Scan this with an authenticator app (1Password, Google Authenticator, Authy, your phone’s Passwords app), then type the code it shows.</span>
                <div class="qr">${step.qr}</div>
                <span class="hint" style="user-select:all;font-family:"JetBrains Mono", monospace;word-break:break-all">${esc(step.secret)}</span>
                ${input('code', '6-digit code', 'text', 'one-time-code', 'inputmode="numeric" maxlength="6" autofocus')}
                <div class="acc-buttons"><button class="btn small" data-act="acc-two-step-cancel">Cancel</button><button class="btn small primary" data-act="acc-two-step-confirm">Turn on</button></div></div>`
            : `<div class="formline"><span class="k">Off. With it on, a stolen password isn’t enough.</span><button class="btn small" data-act="acc-two-step-start">${ic('smartphone', 's13')}Set up…</button></div>`}
      </div>
      <div class="settings-title">Signed-in browsers</div>
      <div class="settings-group">
        ${d.sessions.map((x) => `<div class="formline"><span class="k">${ic(/iPhone|iPad|Android/.test(x.device) ? 'smartphone' : 'monitor', 's13')} ${esc(x.device)}<br><span class="hint">${x.current ? 'This browser · ' : ''}signed in ${ago(x.created)}, last used ${ago(x.seen)}</span></span>
          ${x.current ? '' : `<button class="btn small" data-act="acc-end" data-id="${x.id}">Sign out</button>`}</div>`).join('') || '<div class="formline"><span class="k hint">None.</span></div>'}
        ${d.sessions.filter((x) => !x.current).length ? '<div class="formline"><span class="k"></span><button class="btn small danger" data-act="acc-others">Sign out all others</button></div>' : ''}
      </div>
      <div class="settings-title">App tokens</div>
      <div class="settings-group">
        <div class="formline"><span class="k hint">For the desktop app, scripts, and agents (MCP). Each can be revoked on its own. They can use your work items but not change this page.</span></div>
        ${a.made ? `<div class="formline acc-form"><span class="hint">Copy <b>${esc(a.made.name)}</b> now. It isn’t shown again.</span>
          <div style="display:flex;gap:6px"><input class="field" readonly value="${esc(a.made.token)}" style="font-family:"JetBrains Mono", monospace;font-size:12px" data-keep="acc-made"><button class="btn small" data-act="acc-copy">${ic('copy', 's13')}Copy</button></div></div>` : ''}
        ${d.tokens.map((t) => `<div class="formline"><span class="k">${ic('key-round', 's13')} ${esc(t.name)}<br><span class="hint">made ${ago(t.created)}${t.used ? `, last used ${ago(t.used)}` : ', never used'}</span></span><button class="btn small danger" data-act="acc-revoke" data-id="${t.id}">Revoke</button></div>`).join('')}
        <div class="formline"><span class="k"></span><button class="btn small" data-act="acc-new-token">${ic('plus', 's13')}New token…</button></div>
      </div>
      <div class="settings-title">Connected apps</div>
      <div class="settings-group">
        <div class="formline"><span class="k hint">Apps you allowed by signing in, like Claude on claude.ai (add <b>${esc(location.origin)}/api/mcp</b> as a custom connector). Disconnecting one stops it at once.</span></div>
        ${(d.connections || []).map((c) => `<div class="formline"><span class="k">${ic('link', 's13')} ${esc(c.name)}<br><span class="hint">connected ${ago(c.created)}${c.used ? `, last used ${ago(c.used)}` : ''}</span></span><button class="btn small danger" data-act="acc-disconnect" data-id="${c.id}">Disconnect</button></div>`).join('') || '<div class="formline"><span class="k hint">None.</span></div>'}
      </div>
      ${d.admin ? membersHTML(a) : ''}`;
  }
  return `<div class="sheet" role="dialog" aria-label="Sign-in and security">
    <div class="sheet-head">${ic('shield-check')}<h2>Sign-in and security</h2><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="sheet-body">${body}</div>
  </div>`;
}

const accessActions = {
  'open-access': () => openAccess(),
  'acc-create': async () => {
    const f = overlay.f;
    if (f.new !== f.again) return toast('The two passwords don’t match.', true);
    const response = await postJSON('/api/setup', { name: f.name || '', password: f.new || '', token: '' }).catch(() => null);
    const body = await response?.json().catch(() => ({})) || {};
    if (!response?.ok) {
      // The access token proves it: ask for it when the server wants it.
      if (response?.status === 401) {
        const token = await ask('Access token', { text: 'Enter the access token set on your server (OPENBOARD_TOKEN).', ok: 'Create login' });
        if (!token) return;
        const again = await postJSON('/api/setup', { name: f.name || '', password: f.new || '', token });
        if (!again.ok) return toast((await again.json().catch(() => ({}))).error || 'That didn’t work.', true);
      } else return toast(body.error || 'That didn’t work.', true);
    }
    toast('Login created');
    session = await fetch('/api/session').then((r) => r.json()).catch(() => session);
    openAccess();
  },
  'acc-rename': async () => {
    const name = await ask('User name', { value: overlay.data.name });
    if (!name) return openAccess();
    await account('rename', { name }).catch(() => {});
    session.user = name;
    openAccess();
  },
  'acc-pw': (el) => { overlay.f = { pw: el.dataset.v }; renderOverlay(); },
  'acc-change-pw': async () => {
    const f = overlay.f;
    if (f.new !== f.again) return toast('The two passwords don’t match.', true);
    await account('change_password', { current: f.current || '', new: f.new || '' }).then(() => { toast('Password changed'); overlay.f = {}; refreshAccess(); }).catch(() => {});
  },
  'acc-off': (el) => { overlay.f = { off: el.dataset.v }; renderOverlay(); },
  'acc-two-step-off': async () => {
    await account('two_step_off', { password: overlay.f.password || '' }).then(() => { toast('Two-step sign-in is off'); overlay.f = {}; refreshAccess(); }).catch(() => {});
  },
  'acc-two-step-start': async () => {
    const step = await account('two_step_start').catch(() => null);
    if (step && overlay?.kind === 'access') { overlay.step = step; overlay.f = {}; renderOverlay(); setTimeout(() => $('#overlay [data-k="code"]')?.focus(), 30); }
  },
  'acc-two-step-cancel': () => { overlay.step = null; renderOverlay(); },
  'acc-two-step-confirm': async () => {
    await account('two_step_confirm', { code: (overlay.f.code || '').trim() }).then(() => { toast('Two-step sign-in is on'); overlay.step = null; overlay.f = {}; refreshAccess(); }).catch(() => {});
  },
  'acc-end': async (el) => { await account('end_session', { id: el.dataset.id }).catch(() => {}); refreshAccess(); },
  'acc-others': async () => { await account('sign_out_others').catch(() => {}); toast('Other browsers signed out'); refreshAccess(); },
  'acc-new-token': async () => {
    const name = await ask('New app token', { placeholder: 'Work laptop, Claude, a script…', text: 'Name it after where you’ll use it, so you know which to revoke.', ok: 'Make token' });
    const made = name ? await account('create_token', { name }).catch(() => null) : null;
    await openAccess();
    if (made && overlay?.kind === 'access') { overlay.made = made; renderOverlay(); }
  },
  'acc-disconnect': async (el) => {
    const c = overlay.data.connections.find((x) => x.id === el.dataset.id);
    const ok = await ask(`Disconnect ${c?.name || 'the app'}?`, { text: 'It stops working at once. Connect it again by signing in from the app.', ok: 'Disconnect', danger: true, input: false });
    if (ok) await account('revoke_connection', { id: el.dataset.id }).catch(() => {});
    openAccess();
  },
  'mem-invite': async () => {
    const label = await ask('Invite someone', { placeholder: 'Their name', text: 'They get a link to choose their own user name and password.', ok: 'Make link' });
    const made = label ? await account('invite', { label }).catch(() => null) : null;
    await openAccess();
    if (made && overlay?.kind === 'access') { overlay.invited = { label, link: made.invite }; renderOverlay(); }
  },
  'mem-link': async (el) => {
    const m = overlay.members.find((x) => x.id === el.dataset.id);
    const made = await account('reinvite', { id: el.dataset.id }).catch(() => null);
    await refreshAccess();
    if (made && overlay?.kind === 'access') { overlay.invited = { label: m.name || m.label, link: made.invite, reset: !!m.joined }; renderOverlay(); }
  },
  'mem-copy': () => { navigator.clipboard?.writeText(inviteURL(overlay.invited.link)).then(() => toast('Copied'), () => $('#overlay [data-keep="mem-link"]')?.select()); },
  'mem-disable': async (el) => {
    const m = overlay.members.find((x) => x.id === el.dataset.id);
    const off = !!el.dataset.v;
    if (off && !(await ask(`Turn off ${m.name || m.label}?`, { text: 'They’re signed out, their tokens and links stop working, and their reminders stop. Their data is kept, and Turn on brings it all back.', ok: 'Turn off', danger: true, input: false }))) return openAccess();
    await account('set_disabled', { id: m.id, disabled: off ? 'true' : 'false' }).catch(() => {});
    openAccess();
  },
  'acc-copy': () => { navigator.clipboard?.writeText(overlay.made.token).then(() => toast('Copied'), () => $('#overlay [data-keep="acc-made"]')?.select()); },
  'acc-revoke': async (el) => {
    const t = overlay.data.tokens.find((x) => x.id === el.dataset.id);
    const ok = await ask(`Revoke ${t?.name || 'token'}?`, { text: 'Anything using it stops working at once.', ok: 'Revoke', danger: true, input: false });
    if (ok) await account('revoke_token', { id: el.dataset.id }).catch(() => {});
    openAccess();
  },
};

/* ---------- Read-only share links ---------- */

const SHARE_FIELDS = [['ids', 'Ids, like WEB-12'], ['kind', 'Type'], ['priority', 'Priority'], ['labels', 'Labels'], ['module', 'Module'], ['due', 'Due date']];
const SHARE_DAYS = [[0, 'Never'], [1, '1 day'], [7, '7 days'], [30, '30 days'], [90, '90 days']];
const shareURL = (s) => `${location.origin}/share/${s.token}`;

async function shares(op, args = {}) {
  const response = await postJSON('/api/shares', { op, ...args }).catch(() => null);
  const body = await response?.json().catch(() => ({})) || { error: 'The server can’t be reached.' };
  if (!response?.ok) { toast(body.error || 'That didn’t work.', true); throw new Error(body.error); }
  return body;
}
function openShare(p = project()) {
  if (!p) return;
  openOverlay('share', { pid: p.id, list: null, draft: { name: '', fields: [], done: true, days: 0 }, editing: null });
  refreshShares();
}
async function refreshShares() {
  const body = await shares('list', { project_id: overlay.pid }).catch(() => null);
  if (overlay?.kind === 'share') { overlay.list = body?.shares || []; renderOverlay(); }
}
function shareHTML() {
  const o = overlay, p = I.project.get(o.pid), d = o.draft;
  const fieldBoxes = SHARE_FIELDS.map(([k, label]) => `<label class="check"><input type="checkbox" ${d.fields.includes(k) ? 'checked' : ''} data-change="share-field" data-k="${k}">${label}</label>`).join('');
  const days = `<div class="seg">${SHARE_DAYS.map(([v, label]) => `<button class="${d.days === v ? 'on' : ''}" data-act="share-days" data-v="${v}">${label}</button>`).join('')}</div>`;
  const describe = (s) => {
    const shown = ['titles', 'lanes', ...SHARE_FIELDS.filter(([k]) => s.fields.includes(k)).map(([, l]) => l.split(',')[0].toLowerCase())];
    const end = s.expires ? (s.live ? `works until ${new Date(s.expires * 1000).toLocaleDateString()}` : 'expired') : 'doesn’t expire';
    return `${shown.join(', ')}${s.done ? '' : ', done as a count'} · ${end} · ${s.viewed ? `opened ${ago(s.viewed)}` : 'not opened yet'}`;
  };
  const list = o.list == null ? '<div class="formline"><span class="k hint">Loading…</span></div>'
    : o.list.length ? o.list.map((s) => `<div class="formline"><span class="k" style="min-width:0">${ic('link', 's13')} ${esc(s.name || 'Link')}<br><span class="hint">${esc(describe(s))}</span></span>
        ${s.live ? `<button class="btn small" data-act="share-copy" data-token="${s.token}">${ic('copy', 's13')}Copy</button><a class="btn small" href="${esc(shareURL(s))}" target="_blank" rel="noopener noreferrer">${ic('square-arrow-up-right', 's13')}Open</a>` : ''}
        <button class="btn small danger" data-act="share-revoke" data-token="${s.token}">Turn off</button></div>`).join('')
    : '<div class="formline"><span class="k hint">No links yet.</span></div>';
  return `<div class="sheet" role="dialog" aria-label="Share ${esc(p?.name || '')}">
    <div class="sheet-head">${ic('link')}<h2>Share ${esc(p?.name || '')}</h2><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="sheet-body">
      <p style="margin:0;color:var(--text-2)">Anyone with a link sees this board’s lanes and the names of its work items, and how many are done, as they change. Notes, history, archived items, and your other projects stay private. They can’t change anything.</p>
      <div class="settings-title">Links</div>
      <div class="settings-group">${list}</div>
      <div class="settings-title">New link</div>
      <div class="settings-group">
        <div class="formline"><span class="k">For</span><input class="field" style="max-width:260px" placeholder="Who it’s for" title="Only you see this" value="${esc(d.name)}" data-input="share-name" data-keep="share-name"></div>
        <div class="formline acc-form"><span>Also show</span><div class="checks">${fieldBoxes}</div></div>
        <div class="formline"><span class="k">Show done items</span><input type="checkbox" class="switch" ${d.done ? 'checked' : ''} data-change="share-done"></div>
        <div class="formline"><span class="k">Expires</span>${days}</div>
        <div class="formline"><span class="k"></span><button class="btn primary" data-act="share-create">${ic('link', 's13')}Make link</button></div>
      </div>
      ${location.hostname.endsWith('.ts.net') ? '<p class="hint" style="margin:0">On a private tailnet, only people on it can open links; with public access (Funnel) on, anyone with the link can.</p>' : ''}
    </div>
  </div>`;
}
async function copyText(text) {
  try { await navigator.clipboard.writeText(text); toast('Link copied'); } catch { await ask('Copy this link', { value: text, ok: 'Done' }); }
}
const shareActions = {
  'share-days': (el) => { overlay.draft.days = Number(el.dataset.v); renderOverlay(); },
  'share-create': async () => {
    const d = overlay.draft;
    const made = await shares('create', { project_id: overlay.pid, name: d.name, fields: d.fields, done: d.done, days: d.days || null }).catch(() => null);
    if (!made) return;
    overlay.draft = { name: '', fields: [], done: true, days: 0 };
    await refreshShares();
    copyText(shareURL(made));
  },
  'share-copy': (el) => copyText(`${location.origin}/share/${el.dataset.token}`),
  'share-revoke': async (el) => {
    const s = overlay.list.find((x) => x.token === el.dataset.token);
    const pid = overlay.pid;
    const ok = await ask(`Turn off ${s?.name || 'this link'}?`, { text: 'It stops working at once, for everyone who has it.', ok: 'Turn off', danger: true, input: false });
    if (ok) await shares('revoke', { token: el.dataset.token }).catch(() => {});
    openShare(I.project.get(pid));
  },
};

/* ---------- Markdown export ---------- */

// The options' keys are MarkdownOptions fields (core/src/markdown.rs).
const MD_DETAILS = [['ids', 'Id'], ['lane', 'Lane'], ['priority', 'Priority'], ['kind', 'Type'], ['labels', 'Labels'], ['due', 'Due date'], ['notes', 'Notes'], ['created', 'Created'], ['completed', 'Completed']];
const MD_PARTS = [['summary', 'Summary line'], ['board_notes', 'Board notes'], ['module_descriptions', 'Module descriptions'], ['progress', 'Progress per module'], ['include_done', 'Done items'], ['include_archived', 'Archived items'], ['strike_done', 'Strike through done'], ['mark_overdue', 'Mark overdue'], ['front_matter', 'Front matter (Obsidian)']];
const MD_LAYOUTS = [['sections', 'Sections'], ['checklist', 'Checklist'], ['table', 'Table'], ['work_plan', 'Work plan']];
const MD_GROUPS = [['module', 'Module'], ['lane', 'Lane'], ['module_lane', 'Module, then lane'], ['none', 'None']];
const MD_SORTS = [['board', 'Board order'], ['priority', 'Priority'], ['due', 'Due date']];
const MD_RANGES = [['', 'Any time'], ['this_week', 'This week'], ['next_week', 'Next week'], ['this_month', 'This month'], ['next_30_days', 'Next 30 days'], ['overdue', 'Overdue'], ['custom', 'Custom…']];
const MD_MAX = [[0, 'All'], [3, '3'], [5, '5'], [10, '10'], [20, '20']];
const MD_DEFAULTS = {
  ids: true, lane: true, priority: true, kind: true, labels: true, due: true, notes: true, created: false, completed: false,
  summary: true, board_notes: true, module_descriptions: true, include_done: true, include_archived: false, checklist: false,
  layout: 'sections', group_by: 'module', sort: 'board', progress: true, modules: [], due_from: '', due_to: '', due_range: '',
  include_tbd: true, include_undated: true, max_per_group: 0, front_matter: false, strike_done: true, mark_overdue: true, heading_level: 1,
};
// Saved choices from 0.2.5 had only the checklist flag; modules are per board, so they aren't kept.
function mdOptions(saved) {
  const o = { ...MD_DEFAULTS, ...saved, modules: [] };
  if (!saved?.layout) o.layout = saved?.checklist ? 'checklist' : 'sections';
  o.group_by ||= 'module'; o.sort ||= 'board';
  delete o.today; delete o.utc_offset_minutes;
  return o;
}
function markdownChoices() {
  try { return mdOptions(JSON.parse(localStorage.getItem('openboard.markdown') || '{}')); } catch { return mdOptions({}); }
}
function openMarkdown(p = project()) {
  if (!p) return;
  const o = markdownChoices();
  openOverlay('markdown', { pid: p.id, o, text: null, shown: 'formatted', presets: [], preset: null, custom: !!(o.due_from || o.due_to) && !o.due_range });
  refreshMarkdown();
  loadPresets();
}
async function loadPresets() {
  const list = await api('markdown_presets').catch(() => null);
  if (overlay?.kind === 'markdown' && list) { overlay.presets = list; renderOverlay(); }
}
let markdownAsked = 0;
async function refreshMarkdown() {
  if (overlay?.kind !== 'markdown') return;
  const { pid, o } = overlay;
  localStorage.setItem('openboard.markdown', JSON.stringify({ ...o, modules: [] }));
  const asked = ++markdownAsked;
  const options = { ...o, checklist: o.layout === 'checklist', today: today(), utc_offset_minutes: -new Date().getTimezoneOffset() };
  const response = await fetch('/api/call', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ op: 'markdown', project_id: pid, options }) }).catch(() => null);
  const body = await response?.json().catch(() => null);
  if (asked !== markdownAsked || overlay?.kind !== 'markdown') return;
  if (response?.status === 401) { showLogin(); return; }
  overlay.error = response?.ok ? null : (body?.error || 'The server can’t be reached.');
  if (response?.ok) overlay.text = body.markdown;
  renderOverlay();
}
// Any change to the choices: the preset no longer describes them.
function mdChanged() { overlay.preset = null; refreshMarkdown(); }

function markdownHTML() {
  const o = overlay, p = I.project.get(o.pid), c = o.o;
  const box = (k, label, checked, change = 'md-option') => `<label class="check"><input type="checkbox" ${checked ? 'checked' : ''} data-change="${change}" data-k="${esc(k)}">${esc(label)}</label>`;
  const boxes = (list) => list.map(([k, label]) => box(k, label, c[k])).join('');
  const seg = (act, options, value) => `<div class="seg wrap">${options.map(([v, label]) => `<button class="${String(value) === String(v) ? 'on' : ''}" data-act="${act}" data-v="${v}">${label}</button>`).join('')}</div>`;
  const modules = modulesOf(o.pid);
  const loose = tasksOf(o.pid).some((t) => !t.module_id || !I.module.get(t.module_id));
  const picked = (id) => !c.modules.length || c.modules.includes(id);
  const moduleBoxes = [...modules.map((m) => box(m.id, m.name, picked(m.id), 'md-module')), (loose || !modules.length) ? box('', 'No module', picked(''), 'md-module') : ''].join('');
  const range = o.custom ? 'custom' : c.due_range;
  const presets = (o.presets || []).map((x) => `<button class="${o.preset === x.id ? 'on' : ''}" data-act="md-preset" data-id="${esc(x.id)}">${esc(x.name)}</button>`).join('');
  const chosen = (o.presets || []).find((x) => x.id === o.preset);
  const preview = o.error ? `<p class="hint" style="color:var(--red)">${esc(o.error)}</p>`
    : o.text == null ? '<p class="hint">Loading…</p>'
    : o.shown === 'text' ? `<pre class="md-text">${esc(o.text)}</pre>` : `<div class="md md-formatted">${exportPreview(o.text)}</div>`;
  return `<div class="sheet md-sheet" role="dialog" aria-label="Export ${esc(p?.name || '')} as Markdown">
    <div class="sheet-head">${ic('file-text')}<h2>Export ${esc(p?.name || '')} as Markdown</h2><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="md-columns">
      <div class="sheet-body md-options">
        <div class="md-presets"><span class="settings-title" style="margin:0">Presets</span>
          <div class="seg wrap">${presets}</div>
          <div class="md-preset-actions"><button class="btn small" data-act="md-save-preset">${ic('plus', 's13')}Save as preset…</button>${chosen && !chosen.builtin ? `<button class="btn small danger" data-act="md-delete-preset">${ic('trash-2', 's13')}Delete ${esc(chosen.name)}</button>` : ''}</div>
        </div>
        <div class="settings-group">
          <div class="formline md-line"><span class="k">Layout</span>${seg('md-layout', MD_LAYOUTS, c.layout)}</div>
          <div class="formline md-line"><span class="k">Group by</span>${seg('md-group', MD_GROUPS, c.group_by)}</div>
          <div class="formline md-line"><span class="k">Sort</span>${seg('md-sort', MD_SORTS, c.sort)}</div>
          <div class="formline md-line"><span class="k">Most per group</span>${seg('md-max', MD_MAX, MD_MAX.some(([v]) => v === c.max_per_group) ? c.max_per_group : 'other')}</div>
          <div class="formline md-line"><span class="k">Headings start at</span>${seg('md-heading', [[1, 'H1'], [2, 'H2'], [3, 'H3']], c.heading_level)}</div>
        </div>
        <div class="settings-group">
          <div class="formline md-line"><span class="k">Due</span>${seg('md-range', MD_RANGES, range)}</div>
          ${o.custom ? `<div class="formline md-line"><span class="k">From – to</span><span class="md-dates"><input type="date" class="field" value="${esc(c.due_from)}" data-change="md-from" aria-label="Due from"><span>–</span><input type="date" class="field" value="${esc(c.due_to)}" data-change="md-to" aria-label="Due to"></span></div>` : ''}
          <div class="formline acc-form"><span>Also keep work items</span><div class="checks">${box('include_tbd', 'Due TBD', c.include_tbd)}${box('include_undated', 'With no due date', c.include_undated)}</div></div>
        </div>
        ${modules.length ? `<div class="settings-group"><div class="formline acc-form"><span>Modules</span><div class="checks">${moduleBoxes}</div></div></div>` : ''}
        <div class="settings-group">
          <div class="formline acc-form"><span>Each work item shows</span><div class="checks">${boxes(MD_DETAILS)}</div></div>
          <div class="formline acc-form"><span>Also include</span><div class="checks">${boxes(MD_PARTS)}</div></div>
        </div>
      </div>
      <div class="md-preview-col">
        <div class="md-preview-head"><span class="settings-title" style="margin:0">Preview</span><span class="grow"></span>${seg('md-shown', [['formatted', 'Formatted'], ['text', 'Text']], o.shown)}</div>
        <div class="md-preview">${preview}</div>
      </div>
    </div>
    <div class="sheet-foot"><button class="btn" data-act="md-copy" ${o.text == null ? 'disabled' : ''}>${ic('copy', 's13')}Copy</button><span class="grow"></span><button class="btn primary" data-act="md-save" ${o.text == null ? 'disabled' : ''}>${ic('download', 's13')}Download .md</button></div>
  </div>`;
}
const markdownActions = {
  'md-layout': (el) => { overlay.o.layout = el.dataset.v; mdChanged(); },
  'md-group': (el) => { overlay.o.group_by = el.dataset.v; mdChanged(); },
  'md-sort': (el) => { overlay.o.sort = el.dataset.v; mdChanged(); },
  'md-heading': (el) => { overlay.o.heading_level = Number(el.dataset.v); mdChanged(); },
  'md-max': async (el) => {
    let n = el.dataset.v === 'other' ? null : Number(el.dataset.v);
    if (n == null) return;
    overlay.o.max_per_group = n; mdChanged();
  },
  'md-range': (el) => {
    const v = el.dataset.v, o = overlay.o;
    overlay.custom = v === 'custom';
    o.due_range = overlay.custom ? '' : v;
    if (!overlay.custom) { o.due_from = ''; o.due_to = ''; }
    mdChanged();
  },
  'md-shown': (el) => { overlay.shown = el.dataset.v; renderOverlay(); },
  'md-preset': (el) => {
    const x = overlay.presets.find((p) => p.id === el.dataset.id);
    if (!x) return;
    overlay.o = mdOptions(x.options);
    overlay.custom = !!(overlay.o.due_from || overlay.o.due_to) && !overlay.o.due_range;
    refreshMarkdown();
    overlay.preset = x.id;
  },
  'md-save-preset': async () => {
    const state = overlay;
    const chosen = (state.presets || []).find((x) => x.id === state.preset && !x.builtin);
    const name = await ask('Save as preset', { value: chosen?.name || '', placeholder: 'Weekly status', ok: 'Save' });
    if (name) {
      const saved = await api('save_markdown_preset', { name, options: { ...state.o, checklist: state.o.layout === 'checklist', modules: [] } }).catch(() => null);
      if (saved) { toast(`Saved the preset ${saved.name}`); state.preset = saved.id; }
    }
    overlay = state; render(); loadPresets();
  },
  'md-delete-preset': async () => {
    const state = overlay;
    const chosen = state.presets.find((x) => x.id === state.preset);
    if (chosen && await ask(`Delete ${chosen.name}?`, { text: 'The preset goes, on every device. Your exports stay as they are.', ok: 'Delete', danger: true, input: false })) {
      await api('delete_markdown_preset', { id: chosen.id }).catch(() => null);
      state.preset = null;
    }
    overlay = state; render(); loadPresets();
  },
  'md-copy': async () => {
    try { await navigator.clipboard.writeText(overlay.text); toast('Markdown copied'); } catch { toast('The browser didn’t allow copying. Download it instead.', true); }
  },
  'md-save': async () => {
    const p = I.project.get(overlay.pid);
    const plan = overlay.o.layout === 'work_plan' ? ' work plan' : '';
    const name = `${(p?.name || 'Board').replace(/[\\/:*?"<>|]/g, '')}${plan}.md`;
    const blob = new Blob([overlay.text], { type: 'text/markdown' });
    const file = new File([blob], name, { type: 'text/markdown' });
    if (phone() && navigator.canShare?.({ files: [file] })) { await navigator.share({ files: [file] }).catch(() => {}); return; }
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = name;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 2000);
  },
};
function markdownChange(el) {
  const o = overlay.o;
  switch (el.dataset.change) {
    case 'md-option': o[el.dataset.k] = el.checked; break;
    case 'md-module': {
      const all = [...modulesOf(overlay.pid).map((m) => m.id), ''];
      let picked = o.modules.length ? [...o.modules] : all;
      picked = el.checked ? [...new Set([...picked, el.dataset.k])] : picked.filter((id) => id !== el.dataset.k);
      o.modules = all.every((id) => picked.includes(id)) ? [] : picked;
      break;
    }
    case 'md-from': o.due_from = el.value; break;
    case 'md-to': o.due_to = el.value; break;
    default: return false;
  }
  mdChanged();
  return true;
}

/* ---------- Templates ---------- */

const boardTemplates = () => (D.templates || []).filter((t) => t.kind === 'board');
const plural = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;
function templateSummary(t) {
  if (!t) return '';
  const tasks = t.tasks.length + t.modules.reduce((n, m) => n + m.tasks.length, 0);
  if (t.kind === 'module') return `${plural(tasks, 'work item')}${t.labels.length ? `, ${plural(t.labels.length, 'label')}` : ''}`;
  return `${plural(t.lanes.length, 'lane')}, ${plural(t.modules.length, 'module')}, ${plural(tasks, 'work item')}${t.labels.length ? `, ${plural(t.labels.length, 'label')}` : ''}`;
}
async function saveBoardTemplate(p) {
  const name = await ask('Save board as template', { value: p.name, ok: 'Save template', text: 'Keeps the lanes, labels, modules and their work items, the other work items, and the look, to start new projects from.' });
  if (!name) return;
  const t = await api('save_board_template', { id: p.id, name }).catch(() => null);
  if (t) { toast(`Saved template ${t.name}`); load(); }
}
async function saveModuleTemplate(m) {
  const name = await ask('Save module as template', { value: m.name, ok: 'Save template', text: 'Keeps the module and its work items, to add to any board.' });
  if (!name) return;
  const t = await api('save_module_template', { id: m.id, name }).catch(() => null);
  if (t) { toast(`Saved template ${t.name}`); load(); }
}
async function addTemplate(t, p = project()) {
  if (!p) return;
  const added = await api('add_template_to_project', { template_id: t.id, project_id: p.id }).catch(() => null);
  if (!added) return;
  closeOverlayQuiet();
  toast(added.length === 1 ? `Added ${added[0].name}` : `Added ${plural(added.length, 'module')}`);
  view.project = p.id;
  await load();
  go('modules');
}
function useTemplate(t) {
  if (t.kind === 'board') { openProjectSheet(null, t.id); return; }
  addTemplate(t);
}
function templatesHTML() {
  const list = D.templates || [];
  const row = (t) => `<div class="lrow">${ic(t.kind === 'board' ? 'layout-template' : 'package')}<span class="name">${esc(t.name)}
      <span class="hint" style="display:block">${t.kind === 'board' ? 'Board' : 'Module'} · ${esc(templateSummary(t))}${t.description ? ` · ${esc(t.description)}` : ''}</span></span>
    <button class="btn small" data-act="template-use" data-id="${t.id}">${t.kind === 'board' ? 'New project' : project() ? `Add to ${esc(project().name)}` : 'Add'}</button>
    <button class="btn bare round small" data-act="template-menu" data-id="${t.id}">${ic('ellipsis', 's13')}</button></div>`;
  const boards = list.filter((t) => t.kind === 'board'), modules = list.filter((t) => t.kind === 'module');
  return `<div class="sheet" role="dialog" aria-label="Templates">
    <div class="sheet-head">${ic('layout-template')}<h2>Templates</h2><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="sheet-body" style="gap:10px">
      ${list.length ? '' : `<p style="margin:0;color:var(--text-2)">No templates yet. Save a board from its project menu (<b>Save board as template…</b>), or a module from its menu on the Modules page.</p>`}
      ${boards.length ? `<div class="settings-title">Boards: start a new project with these lanes, modules, and work items</div><div style="display:flex;flex-direction:column;gap:2px">${boards.map(row).join('')}</div>` : ''}
      ${modules.length ? `<div class="settings-title">Modules: add one, with its work items, to any board</div><div style="display:flex;flex-direction:column;gap:2px">${modules.map(row).join('')}</div>` : ''}
    </div>
  </div>`;
}
const templateActions = {
  'open-templates': () => openOverlay('templates'),
  'proj-template': (el) => { overlay.draft.template = el.dataset.v; renderOverlay(); },
  'template-use': (el) => useTemplate(D.templates.find((t) => t.id === el.dataset.id)),
  'template-menu': (el) => {
    const t = D.templates.find((x) => x.id === el.dataset.id);
    openMenu(el, [
      t.kind === 'board' && project() && { label: `Add its modules to ${project().name}`, icon: 'package', act: () => addTemplate(t) },
      { label: 'Rename…', icon: 'pencil', act: async () => { const name = await ask('Rename template', { value: t.name }); if (name) { await api('rename_template', { id: t.id, name, description: t.description }).catch(() => null); await load(); } openOverlay('templates'); } },
      { label: 'Description…', icon: 'text-align-start', act: async () => { const d = await ask('Description', { value: t.description, multiline: true, optional: true, placeholder: 'When to use it' }); if (d !== null) { await api('rename_template', { id: t.id, name: t.name, description: d }).catch(() => null); await load(); } openOverlay('templates'); } },
      '-',
      { label: 'Delete template…', icon: 'trash-2', danger: true, act: async () => { if (await confirmDelete(`Delete ${t.name}?`, 'Projects made from it stay as they are.')) { await api('delete_template', { id: t.id }).catch(() => null); await load(); } openOverlay('templates'); } },
    ].filter(Boolean));
  },
  'module-from-template': (el) => {
    const list = D.templates || [];
    openMenu(el, [
      ...list.filter((t) => t.kind === 'module').map((t) => ({ label: t.name, icon: 'package', act: () => addTemplate(t) })),
      ...(list.some((t) => t.kind === 'board') && list.some((t) => t.kind === 'module') ? ['-'] : []),
      ...list.filter((t) => t.kind === 'board').map((t) => ({ label: `All modules of ${t.name}`, icon: 'layout-template', act: () => addTemplate(t) })),
      '-',
      { label: 'Templates…', icon: 'layout-template', act: () => openOverlay('templates') },
    ]);
  },
};

/* ---------- Ask (a small form) ---------- */

function ask(title, { value = '', placeholder = '', ok = 'Save', text = '', danger = false, input = true, multiline = false, optional = false } = {}) {
  return new Promise((resolve) => openOverlay('ask', { title, value, placeholder, ok, text, danger, input, multiline, optional, resolve }));
}
function askHTML() {
  const a = overlay;
  return `<div class="sheet" style="max-width:420px" role="dialog" aria-label="${esc(a.title)}">
    <div class="sheet-head"><h2>${esc(a.title)}</h2></div>
    <div class="sheet-body">${a.text ? `<p style="margin:0;color:var(--text-2)">${esc(a.text)}</p>` : ''}
      ${a.input ? (a.multiline ? `<textarea class="field" autofocus placeholder="${esc(a.placeholder)}" data-input="ask" data-keep="ask">${esc(a.value)}</textarea>` : `<input class="field" autofocus placeholder="${esc(a.placeholder)}" value="${esc(a.value)}" data-input="ask" data-keep="ask" enterkeyhint="done">`) : ''}</div>
    <div class="sheet-foot"><span class="grow"></span><button class="btn" data-act="close-overlay">Cancel</button><button class="btn ${a.danger ? 'danger' : 'primary'}" data-act="ask-ok" ${a.input ? '' : 'autofocus'}>${esc(a.ok)}</button></div>
  </div>`;
}
function askOK() {
  const a = overlay;
  if (!a) return;
  const value = a.input ? a.value.trim() : true;
  if (a.input && !value && !a.optional) return;
  overlay = null;
  $('#overlay').innerHTML = '';
  a.resolve(value);
  render();
}
const confirmDelete = (title, text, ok = 'Delete') => (settings.confirmDeletes ? ask(title, { text, ok, danger: true, input: false }) : Promise.resolve(true));

/* ---------- All projects ---------- */

function projectsHTML() {
  const all = [...D.projects].sort((a, b) => (a.archived - b.archived) || byOrder(a, b));
  return `<div class="sheet" role="dialog" aria-label="Projects">
    <div class="sheet-head">${ic('layers')}<h2>Projects</h2><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="sheet-body" style="gap:2px">${all.map((p, i) => `<div class="lrow" style="${p.archived ? 'opacity:.55' : ''}">${glyph(p)}<span class="name">${esc(p.name)} <span style="color:var(--text-3);font-weight:400">${esc(p.key)}</span></span>
      <span class="n">${p.archived ? 'Archived' : `${tasksOf(p.id).filter((t) => t.status !== 'done').length} open`}</span>
      ${p.archived ? `<button class="btn small" data-act="unarchive-project" data-id="${p.id}">Restore</button>` : `<button class="btn small" data-act="space" data-id="${p.id}">Open</button>`}
      <button class="btn bare round small" data-act="manage-menu" data-id="${p.id}" data-i="${i}">${ic('ellipsis', 's13')}</button></div>`).join('')}</div>
    <div class="sheet-foot"><button class="btn" data-act="open-templates">${ic('layout-template', 's13')}Templates</button><span class="grow"></span><button class="btn primary" data-act="new-project">${ic('plus', 's13')}New project</button></div>
  </div>`;
}

/* ================= Actions ================= */

function go(page) {
  view.page = page;
  if (page !== 'work') { view.module = null; view.label = null; }
  view.drawer = false;
  if (page === 'archive') { archived = null; api('archived_tasks', { project_id: view.project }).then((a) => { archived = a; render(); }).catch(() => {}); }
  saveView();
  render();
  $('#page .content')?.scrollTo?.(0, 0);
}
function openSpace(id) {
  if (view.project !== id) { view.task = null; view.module = null; view.label = null; view.priorities = []; view.kinds = []; }
  view.project = id;
  if (view.page === 'home') view.page = 'work';
  if (view.page === 'calendar-all') view.page = 'calendar';
  closeOverlayQuiet();
  go(view.page);
}
function closeOverlayQuiet() { if (overlay) { if (overlay.kind === 'theme') saveTheme(); overlay = null; $('#overlay').innerHTML = ''; } closeMenu(); }
function openTask(id) {
  const t = I.task.get(id);
  if (!t) return;
  closeOverlayQuiet();
  if (t.project_id !== view.project) { view.project = t.project_id; view.module = null; view.label = null; if (view.page === 'home') view.page = 'work'; }
  if (view.task !== id) editingNotes = false;
  view.task = id;
  view.drawer = false;
  if (view.panelTab === 'history') loadHistory(id);
  saveView();
  render();
  if (!phone()) $(`.card[data-task="${id}"]`)?.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' });
}
function closePanel() { saveOpenFields(); view.task = null; editingNotes = false; render(); }
function filterModule(id) { view.page = 'work'; view.module = view.module === id && view.page === 'work' ? null : id; view.label = null; view.drawer = false; saveView(); render(); }
function filterLabel(id) { view.page = 'work'; view.label = id; view.module = null; view.drawer = false; saveView(); render(); }

// Local changes show at once; the server's answer (and its live event) brings the saved state.
function updateTask(id, changes) {
  const t = I.task.get(id);
  if (!t) return;
  const fields = Object.keys(changes);
  const text = fields.length === 1 && (fields[0] === 'title' || fields[0] === 'notes');
  remember(`${fields[0] === 'label_ids' ? 'labels' : fields[0] === 'due_date' ? 'due date' : fields[0] === 'module_id' ? 'module' : fields[0] === 'estimate_minutes' ? 'estimate' : fields[0]} change`, [id], text ? `${id}:${fields[0]}` : null);
  Object.assign(t, changes);
  histories.delete(id);
  render();
  return send('update_task', { id, ...changes }).then(() => { if (view.task === id && view.panelTab === 'history') loadHistory(id); });
}

function moveTaskLocally(id, laneId, index) {
  const t = I.task.get(id);
  const lane = I.lane.get(laneId);
  if (!t || !lane) return;
  const from = I.byLane.get(t.lane_id) || [];
  from.splice(from.indexOf(t), 1);
  from.forEach((x, i) => { x.sort_order = i; });
  const to = I.byLane.get(laneId) || [];
  I.byLane.set(laneId, to);
  to.splice(Math.min(index, to.length), 0, t);
  to.forEach((x, i) => { x.sort_order = i; });
  t.lane_id = laneId;
  t.status = lane.status;
  t.completed_at = lane.status === 'done' ? t.completed_at || Date.now() : null;
}
function moveTask(id, laneId, index) {
  remember('move', [id]);
  moveTaskLocally(id, laneId, index);
  histories.delete(id);
  render();
  send('move_task', { id, lane_id: laneId, index });
}
function moveSelected(step) {
  const t = view.task && I.task.get(view.task);
  if (!t) return;
  const lanes = lanesOf(t.project_id);
  const i = lanes.findIndex((l) => l.id === t.lane_id) + step;
  if (i < 0 || i >= lanes.length) return;
  moveTask(t.id, lanes[i].id, 0);
  toast(`Moved to ${lanes[i].name}`);
}
function markDone(id) {
  const t = I.task.get(id);
  if (!t) return;
  const done = lanesOf(t.project_id).find((l) => l.status === 'done');
  if (done && t.lane_id !== done.id) { moveTask(t.id, done.id, 0); toast(`${ref(t)} done`); }
}

let titleTimer = 0, notesTimer = 0;
function saveTitle() {
  clearTimeout(titleTimer);
  const el = $('#panel .title-input');
  const t = view.task && I.task.get(view.task);
  if (!el || !t) return;
  const title = el.value.replace(/\n/g, ' ').trim();
  if (title && title !== t.title) updateTask(t.id, { title });
}
function saveNotes() {
  clearTimeout(notesTimer);
  const el = $('#panel .notes-edit');
  const t = view.task && I.task.get(view.task);
  if (!el || !t) return;
  if (el.value !== t.notes) { remember('notes change', [t.id], `${t.id}:notes`); t.notes = el.value; send('update_task', { id: t.id, notes: el.value }); histories.delete(t.id); }
}
function saveOpenFields() { saveTitle(); saveNotes(); }

async function exportData(p) {
  try {
    const response = await fetch(p ? `/api/export?project=${encodeURIComponent(p.id)}` : '/api/export');
    if (!response.ok) throw new Error();
    const blob = await response.blob();
    const name = p ? `OpenBoard ${p.name}.json` : `OpenBoard ${today()}.json`;
    const file = new File([blob], name, { type: 'application/json' });
    // Phones save through the share sheet ("Save to Files").
    if (phone() && navigator.canShare?.({ files: [file] })) { await navigator.share({ files: [file] }).catch(() => {}); return; }
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = name;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 2000);
  } catch { toast('Export didn’t work.', true); }
}
function importData() {
  closeOverlayQuiet();
  const input = document.createElement('input');
  input.type = 'file';
  input.accept = '.json,application/json';
  input.onchange = async () => {
    const file = input.files[0];
    if (!file) return;
    const json = await file.text();
    const anchor = { x: innerWidth / 2 - 120, y: innerHeight / 3 };
    openMenu(anchor, [
      { head: `Import ${file.name}` },
      { label: 'Merge into my data', icon: 'layers', act: () => runImport(json, false) },
      { label: 'Replace all my data', icon: 'trash-2', danger: true, act: async () => { if (await ask('Replace everything?', { text: 'This deletes every project and work item on the server, on all your devices, and loads the file instead.', ok: 'Replace', danger: true, input: false })) runImport(json, true); } },
    ]);
  };
  input.click();
}
async function runImport(json, replace) {
  const summary = await api('import', { json, replace }).catch(() => null);
  if (summary) { toast(`Imported ${summary.projects} projects, ${summary.tasks} work items`); load(); }
}

function projectMenu(anchor, p = project()) {
  if (!p) return;
  openMenu(anchor, [
    { label: 'Edit theme…', icon: 'palette', act: () => { view.project = p.id; openTheme(); } },
    { label: 'Name, key, and icon…', icon: 'pencil', act: () => openProjectSheet(p) },
    { label: 'New lane…', icon: 'columns-3', act: () => newLane(p) },
    '-',
    { label: 'Share read-only link…', icon: 'link', act: () => openShare(p) },
    { label: 'Save board as template…', icon: 'layout-template', act: () => saveBoardTemplate(p) },
    { label: 'Export project', icon: 'download', act: () => exportData(p) },
    { label: 'Export as Markdown…', icon: 'file-text', act: () => openMarkdown(p) },
    { label: 'Archive project', icon: 'archive', act: () => archiveProject(p) },
    { label: 'Delete project…', icon: 'trash-2', danger: true, act: () => deleteProject(p) },
    '-',
    { label: 'All projects', icon: 'layers', act: () => openOverlay('projects') },
  ]);
}
async function archiveProject(p) {
  await api('set_project_archived', { id: p.id, archived: true }).catch(() => null);
  toast(`Archived ${p.name}`);
  if (view.project === p.id) { view.project = null; view.task = null; }
  load();
}
async function deleteProject(p) {
  if (!(await ask(`Delete ${p.name}?`, { text: `This deletes the project and its ${tasksOf(p.id).length} work items for good, on every device. Archive it instead to keep it.`, ok: 'Delete', danger: true, input: false }))) return;
  await api('delete_project', { id: p.id }).catch(() => null);
  if (view.project === p.id) { view.project = null; view.task = null; }
  load();
}
function newLane(p = project()) {
  openMenu({ x: innerWidth / 2 - 100, y: innerHeight / 3 }, [{ head: 'New lane of type' }, ...['todo', 'doing', 'done'].map((s) => ({
    label: STATUS_NAME[s], html: statusIcon(s), act: async () => {
      const name = await ask('New lane', { placeholder: STATUS_NAME[s], ok: 'Add' });
      if (name) { await api('create_lane', { project_id: p.id, name, status: s }).catch(() => null); load(); }
    },
  }))]);
}
function laneMenu(anchor, id) {
  const lane = I.lane.get(id);
  if (!lane) return;
  const lanes = lanesOf(lane.project_id);
  const i = lanes.indexOf(lane);
  const others = lanes.filter((l) => l.id !== id);
  openMenu(anchor, [
    { label: 'New work item', icon: 'plus', act: () => newTask(id) },
    { label: 'Rename…', icon: 'pencil', act: async () => { const name = await ask('Rename lane', { value: lane.name }); if (name) { await api('rename_lane', { id, name }).catch(() => null); load(); } } },
    lane.status !== 'backlog' && i > 1 && { label: 'Move left', icon: 'chevron-left', act: () => { send('move_lane', { id, index: i - 1 }); } },
    lane.status !== 'backlog' && i < lanes.length - 1 && { label: 'Move right', icon: 'chevron-right', act: () => { send('move_lane', { id, index: i + 1 }); } },
    lane.status !== 'backlog' && '-',
    lane.status !== 'backlog' && { label: 'Delete lane…', icon: 'trash-2', danger: true, act: () => {
      const count = (I.byLane.get(id) || []).length;
      if (!count) { confirmDelete(`Delete ${lane.name}?`, 'The lane is empty.').then((ok) => ok && send('delete_lane', { id, move_to: '' }).then(load)); return; }
      openMenu(anchor, [{ head: `Move its ${count} work items to` }, ...others.map((o) => ({ label: o.name, html: statusIcon(o.status), act: () => send('delete_lane', { id, move_to: o.id }).then(load) }))]);
    } },
  ].filter(Boolean));
}
function taskMenu(anchor, t) {
  const pinned = (I.pins.get(t.project_id) || []).some((p) => p.kind === 'task' && p.item_id === t.id);
  openMenu(anchor, [
    { label: pinned ? 'Unpin' : 'Pin to sidebar', icon: pinned ? 'pin-off' : 'pin', act: () => send(pinned ? 'unpin' : 'pin', { kind: 'task', item_id: t.id }) },
    { label: 'Copy id', icon: 'copy', sub: ref(t), act: () => navigator.clipboard?.writeText(ref(t)).then(() => toast(`Copied ${ref(t)}`)) },
    t.status !== 'done' && { label: 'Mark done', icon: 'circle-check-big', sub: keysText('done'), act: () => markDone(t.id) },
    { label: 'Add to calendar…', icon: 'calendar-plus', sub: keysText('add-to-calendar'), act: () => openEvent(t.id) },
    '-',
    { label: 'Archive', icon: 'archive', act: async () => { remember('archive', [t.id]); await api('archive_task', { id: t.id }).catch(() => null); toast(`Archived ${ref(t)} · ${MOD}Z undoes`); view.task = null; load(); } },
    { label: 'Delete…', icon: 'trash-2', danger: true, act: async () => {
      if (!(await confirmDelete(`Delete ${ref(t)}?`, 'It goes for good, with its history. Archive keeps it.'))) return;
      await api('delete_task', { id: t.id }).catch(() => null); view.task = null; load();
    } },
  ].filter(Boolean));
}
function pickLabels(anchor, pid, selected, apply) {
  const labels = labelsOf(pid);
  const items = () => [
    ...labels.map((l) => ({ label: l.name, html: `<i class="dot" style="width:9px;height:9px;border-radius:50%;background:${tokenVar(l.color)};margin:0 3px"></i>`, checked: selected.includes(l.id), act: () => {
      const i = selected.indexOf(l.id);
      if (i >= 0) selected.splice(i, 1); else selected.push(l.id);
      apply([...selected]);
      openMenu(anchor, items(), { keepOpen: true });
    } })),
    labels.length ? '-' : { head: 'No labels yet' },
    { label: 'New label…', icon: 'plus', act: () => newLabel(pid) },
  ];
  openMenu(anchor, items(), { keepOpen: true });
}
async function newLabel(pid = view.project) {
  const name = await ask('New label', { placeholder: 'Design', ok: 'Next' });
  if (!name) return;
  openMenu({ x: innerWidth / 2 - 100, y: innerHeight / 3 }, [{ head: `Color for ${name}` }, ...TOKENS.map((t) => ({ label: t[0].toUpperCase() + t.slice(1), html: `<i class="dot" style="width:10px;height:10px;border-radius:50%;background:${tokenVar(t)};margin:0 2px"></i>`, act: async () => { await api('create_label', { project_id: pid, name, color: t }).catch(() => null); load(); } }))]);
}
async function newModule(pid = view.project) {
  const name = await ask('New module', { placeholder: 'Launch', ok: 'Next' });
  if (!name) return;
  const description = await ask(`Describe ${name}`, { placeholder: 'Optional', ok: 'Create', multiline: true, optional: true });
  if (description === null) return;
  await api('create_module', { project_id: pid, name, description }).catch(() => null);
  load();
}

/* ---------- Click handlers ---------- */

const A = {
  go: (el) => { if (el.dataset.page === 'today') view.todayOffset = 0; go(el.dataset.page); },
  'today-check': (el) => { const t = I.task.get(el.dataset.id); if (t && t.status !== 'done') markDone(t.id); },
  'today-plan': (el) => plan(el.dataset.id),
  'today-unplan': (el) => unplan(el.dataset.id),
  'today-tomorrow': (el) => planTomorrow(el.dataset.id),
  'today-move-open': () => moveOpenToTomorrow(),
  'today-shift': (el) => { const v = Number(el.dataset.v); view.todayOffset = v === 0 ? 0 : (view.todayOffset || 0) + v; view.todayQuery = ''; render(); },
  'toggle-today': () => toggleToday(view.task),
  'open-review': () => openReview(0),
  'review-shift': (el) => openReview(Math.min(0, overlay.offset + Number(el.dataset.v))),
  'review-copy': () => copyText(overlay.review.markdown).then(() => toast('Copied')),
  'rem-new-topic': () => saveReminders({ ntfy_topic: randomTopic() }),
  'rem-test': async () => { if (await api('test_reminder').catch(() => null)) toast('Sent. It should show on your phone in a few seconds.'); },
  space: (el) => openSpace(el.dataset.id),
  task: (el) => openTask(el.dataset.id),
  search: () => openOverlay('search', { query: '', results: null }),
  'toggle-sidebar': () => setSetting('sidebarVisible', !settings.sidebarVisible),
  'open-drawer': () => { view.drawer = true; render(); },
  'close-drawer': () => { view.drawer = false; render(); },
  'switch-project': (el) => openMenu(el, [
    choice('Home', view.page === 'home', () => go('home'), { icon: 'house' }), choice('Today', view.page === 'today', () => { view.todayOffset = 0; go('today'); }, { icon: 'sun' }), '-',
    ...I.active.map((p) => choice(p.name, p.id === view.project && view.page !== 'home', () => openSpace(p.id), { html: glyph(p), sub: p.key })),
    '-', { label: 'New project', icon: 'plus', act: () => openProjectSheet() },
  ]),
  projects: () => openOverlay('projects'),
  'new-project': () => openProjectSheet(),
  'project-menu': (el) => projectMenu(el),
  fold: (el, e) => {
    if (e.target.closest('.add')) return;
    settings.folded = { ...settings.folded, [el.dataset.id]: !settings.folded[el.dataset.id] };
    saveSettings(); render();
  },
  'new-module': (el, e) => { e.stopPropagation(); newModule(); },
  'new-label': (el, e) => { e.stopPropagation(); newLabel(); },
  'filter-module': (el) => filterModule(el.dataset.id),
  'filter-label': (el) => filterLabel(el.dataset.id),
  unfilter: (el) => {
    const k = el.dataset.k;
    if (k === 'all') { view.module = view.label = null; view.priorities = []; view.kinds = []; }
    else if (k === 'module') view.module = null;
    else if (k === 'label') view.label = null;
    else if (k.startsWith('priority:')) view.priorities = view.priorities.filter((v) => v !== k.slice(9));
    else if (k.startsWith('kind:')) view.kinds = view.kinds.filter((v) => v !== k.slice(5));
    saveView(); render();
  },
  'filter-menu': (el) => {
    const p = project();
    const toggleIn = (list, v) => { const i = list.indexOf(v); if (i >= 0) list.splice(i, 1); else list.push(v); render(); A['filter-menu'](el); };
    openMenu(el, [
      { head: 'Priority' }, ...PRIORITIES.slice().reverse().map((v) => choice(PRIORITY_NAME[v], view.priorities.includes(v), () => toggleIn(view.priorities, v), { html: prioIcon(v) })),
      { head: 'Type' }, ...KINDS.map((v) => choice(KIND_NAME[v], view.kinds.includes(v), () => toggleIn(view.kinds, v), { html: kindIcon(v) })),
      modulesOf(p.id).length && { head: 'Module' }, ...modulesOf(p.id).map((m) => choice(m.name, view.module === m.id, () => { view.module = view.module === m.id ? null : m.id; render(); A['filter-menu'](el); }, { icon: 'package' })),
      labelsOf(p.id).length && { head: 'Label' }, ...labelsOf(p.id).map((l) => choice(l.name, view.label === l.id, () => { view.label = view.label === l.id ? null : l.id; render(); A['filter-menu'](el); }, { html: `<i class="dot" style="width:9px;height:9px;border-radius:50%;background:${tokenVar(l.color)};margin:0 3px"></i>` })),
      filtering() && '-', filtering() && { label: 'Clear filters', icon: 'x', act: () => A.unfilter({ dataset: { k: 'all' } }) },
    ].filter(Boolean), { keepOpen: true });
  },
  'display-menu': (el) => {
    const flip = (k) => { settings[k] = !settings[k]; saveSettings(); applySettings(); render(); A['display-menu'](el); };
    openMenu(el, [
      { head: 'Layout' },
      choice('Board', settings.workLayout === 'board', () => { setSetting('workLayout', 'board'); A['display-menu'](el); }, { icon: 'columns-3' }),
      choice('List', settings.workLayout === 'list', () => { setSetting('workLayout', 'list'); A['display-menu'](el); }, { icon: 'list' }),
      { head: 'Density' },
      choice('Comfortable', settings.cardDensity !== 'compact', () => { setSetting('cardDensity', 'comfortable'); A['display-menu'](el); }),
      choice('Compact', settings.cardDensity === 'compact', () => { setSetting('cardDensity', 'compact'); A['display-menu'](el); }),
      { head: 'Show' },
      choice('Id and type', settings.showTaskID, () => flip('showTaskID')),
      choice('Priority', settings.showPriority, () => flip('showPriority')),
      choice('Due date', settings.showDueDate, () => flip('showDueDate')),
      choice('Labels', settings.showLabels, () => flip('showLabels')),
      choice('Module', settings.showModule, () => flip('showModule')),
    ], { keepOpen: true });
  },
  layout: (el) => setSetting('workLayout', el.dataset.v),
  'lane-tab': (el) => {
    const board = $('.board');
    const lane = $$('.lane', board)[Number(el.dataset.i)];
    if (board && lane) board.scrollTo({ left: lane.offsetLeft - (board.clientWidth - lane.offsetWidth) / 2, behavior: 'smooth' });
  },
  'lane-menu': (el) => laneMenu(el, el.dataset.id),
  'new-lane': () => newLane(),
  'new-task': (el) => newTask(el.dataset.lane),
  'module-menu': (el) => {
    const m = I.module.get(el.dataset.id);
    const pinned = (I.pins.get(m.project_id) || []).some((p) => p.kind === 'module' && p.item_id === m.id);
    openMenu(el, [
      { label: 'Rename…', icon: 'pencil', act: async () => { const name = await ask('Rename module', { value: m.name }); if (name) send('update_module', { id: m.id, name }); } },
      { label: 'Description…', icon: 'text-align-start', act: async () => { const d = await ask('Description', { value: m.description, multiline: true, placeholder: 'What this module is for', optional: true }); if (d !== null) send('update_module', { id: m.id, description: d }); } },
      { label: pinned ? 'Unpin' : 'Pin to sidebar', icon: pinned ? 'pin-off' : 'pin', act: () => send(pinned ? 'unpin' : 'pin', { kind: 'module', item_id: m.id }) },
      { label: 'Save as template…', icon: 'layout-template', act: () => saveModuleTemplate(m) },
      '-',
      { label: 'Delete module…', icon: 'trash-2', danger: true, act: async () => { if (await confirmDelete(`Delete ${m.name}?`, 'Its work items stay, without a module.')) { if (view.module === m.id) view.module = null; send('delete_module', { id: m.id }); } } },
    ]);
  },
  'label-menu': (el) => {
    const l = I.label.get(el.dataset.id);
    openMenu(el, [
      { label: 'Rename…', icon: 'pencil', act: async () => { const name = await ask('Rename label', { value: l.name }); if (name) send('update_label', { id: l.id, name }); } },
      { label: 'Color', icon: 'palette', act: () => openMenu(el, TOKENS.map((t) => choice(t[0].toUpperCase() + t.slice(1), l.color === t, () => send('update_label', { id: l.id, color: t }), { html: `<i class="dot" style="width:10px;height:10px;border-radius:50%;background:${tokenVar(t)};margin:0 2px"></i>` }))) },
      '-',
      { label: 'Delete label…', icon: 'trash-2', danger: true, act: async () => { if (await confirmDelete(`Delete ${l.name}?`, 'It comes off every work item that has it.')) { if (view.label === l.id) view.label = null; send('delete_label', { id: l.id }); } } },
    ]);
  },
  restore: async (el) => { await api('restore_task', { id: el.dataset.id }).catch(() => null); toast('Restored'); go('archive'); load(); },
  'delete-archived': async (el) => {
    if (!(await confirmDelete('Delete for good?', 'This work item and its history go for good.'))) return;
    await api('delete_task', { id: el.dataset.id }).catch(() => null); go('archive');
  },

  // Panel
  'close-panel': () => closePanel(),
  'task-menu': (el) => taskMenu(el, I.task.get(view.task)),
  'panel-tab': (el) => { saveOpenFields(); view.panelTab = el.dataset.v; if (view.panelTab === 'history') loadHistory(view.task); renderPanel(); },
  'due-tbd': () => { const t = I.task.get(view.task); if (t) updateTask(t.id, { due_date: t.due_date === TBD ? null : TBD }); },
  'draft-tbd': () => { overlay.draft.due_date = overlay.draft.due_date === TBD ? '' : TBD; renderOverlay(); },
  'edit-notes': (el, e) => {
    if (e.target.closest('a, input')) return;
    editingNotes = true; renderPanel();
    const ta = $('#panel .notes-edit'); ta?.focus(); ta?.setSelectionRange(ta.value.length, ta.value.length);
  },
  check: (el) => {
    const t = I.task.get(view.task);
    const lines = t.notes.split('\n');
    const i = Number(el.dataset.line);
    lines[i] = lines[i].replace(/\[( |x|X)\]/, (_, c) => (c === ' ' ? '[x]' : '[ ]'));
    updateTask(t.id, { notes: lines.join('\n') });
  },
  'pick-lane': (el) => {
    const t = I.task.get(view.task);
    openMenu(el, lanesOf(t.project_id).map((l) => choice(l.name, l.id === t.lane_id, () => { if (l.id !== t.lane_id) moveTask(t.id, l.id, 0); }, { html: statusIcon(l.status) })));
  },
  'pick-priority': (el) => {
    const t = I.task.get(view.task);
    openMenu(el, PRIORITIES.slice().reverse().map((p) => choice(PRIORITY_NAME[p], t.priority === p, () => updateTask(t.id, { priority: p }), { html: prioIcon(p) })));
  },
  'pick-kind': (el) => {
    const t = I.task.get(view.task);
    openMenu(el, KINDS.map((k) => choice(KIND_NAME[k], t.kind === k, () => updateTask(t.id, { kind: k }), { html: kindIcon(k) })));
  },
  'pick-module': (el) => {
    const t = I.task.get(view.task);
    openMenu(el, [choice('No module', !t.module_id, () => updateTask(t.id, { module_id: null }), { icon: 'ban' }), ...modulesOf(t.project_id).map((m) => choice(m.name, t.module_id === m.id, () => updateTask(t.id, { module_id: m.id }), { icon: 'package' })), '-', { label: 'New module…', icon: 'plus', act: () => newModule(t.project_id) }]);
  },
  'pick-labels': (el) => {
    const t = I.task.get(view.task);
    pickLabels(el, t.project_id, [...t.label_ids], (ids) => updateTask(t.id, { label_ids: ids }));
  },

  // Menus and sheets
  'menu-item': (el) => {
    const item = menuItems[Number(el.dataset.i)];
    if (!item) return;
    const keep = $('#menu').dataset.keep === '1' && item.checked !== undefined;
    if (!keep) closeMenu();
    item.act?.();
  },
  'close-menu': () => closeMenu(),
  scrim: (el, e) => { if (e.target === el) closeOverlay(); },
  'close-overlay': () => closeOverlay(),
  'search-pick': (el) => { const it = overlay.items[Number(el.dataset.i)]; closeOverlayQuiet(); it?.run(); render(); },
  'create-task': () => createTask(),
  'draft-lane': (el) => openMenu(el, lanesOf(view.project).map((l) => choice(l.name, overlay.draft.lane_id === l.id, () => { overlay.draft.lane_id = l.id; renderOverlay(); }, { html: statusIcon(l.status) }))),
  'draft-priority': (el) => openMenu(el, PRIORITIES.slice().reverse().map((p) => choice(PRIORITY_NAME[p], overlay.draft.priority === p, () => { overlay.draft.priority = p; renderOverlay(); }, { html: prioIcon(p) }))),
  'draft-kind': (el) => openMenu(el, KINDS.map((k) => choice(KIND_NAME[k], overlay.draft.kind === k, () => { overlay.draft.kind = k; renderOverlay(); }, { html: kindIcon(k) }))),
  'draft-module': (el) => openMenu(el, [choice('No module', !overlay.draft.module_id, () => { overlay.draft.module_id = ''; renderOverlay(); }, { icon: 'ban' }), ...modulesOf(view.project).map((m) => choice(m.name, overlay.draft.module_id === m.id, () => { overlay.draft.module_id = m.id; renderOverlay(); }, { icon: 'package' }))]),
  'draft-labels': (el) => pickLabels(el, view.project, overlay.draft.label_ids, (ids) => { overlay.draft.label_ids = ids; renderOverlay(); }),
  'proj-color': (el) => { overlay.draft.color = el.dataset.v; renderOverlay(); },
  'proj-icon': (el) => { overlay.draft.icon = el.dataset.v; renderOverlay(); },
  'save-project': () => saveProject(),
  'theme-count': (el) => {
    const p = project();
    const n = Number(el.dataset.v);
    let colors = p.theme_colors.length ? [...p.theme_colors] : [TOKEN_HEX[p.color] || TOKEN_HEX.indigo];
    while (colors.length < n) colors.push(mix(colors[colors.length - 1], '#FFFFFF', 0.35));
    p.theme_colors = colors.slice(0, n);
    applyTheme(p); renderOverlay();
  },
  'theme-preset': (el) => {
    const presets = [['#8B7CF6', '#D98CE0'], ['#FF9500', '#FF2D55'], ['#30B0C7', '#34C759'], ['#007AFF', '#5856D6', '#AF52DE'], ['#FFCC00', '#FF9500'], ['#8E8E93'], ['#1C1C1E', '#3A3A3C']];
    const p = project();
    p.theme_colors = presets[Number(el.dataset.i)];
    applyTheme(p); renderOverlay();
  },
  'theme-mode': (el) => { const p = project(); p.theme_mode = el.dataset.v; applyTheme(p); render(); },
  set: (el) => setSetting(el.dataset.k, el.dataset.v),
  export: () => exportData(),
  import: () => importData(),
  logout: async () => { await fetch('/api/logout', { method: 'POST' }); location.reload(); },
  ...accessActions,
  ...shareActions,
  ...markdownActions,
  ...templateActions,
  'ask-ok': () => askOK(),
  'unarchive-project': async (el) => { await api('set_project_archived', { id: el.dataset.id, archived: false }).catch(() => null); load(); },
  'manage-menu': (el) => {
    const p = I.project.get(el.dataset.id);
    const active = I.active;
    const i = active.indexOf(p);
    openMenu(el, [
      !p.archived && i > 0 && { label: 'Move up', icon: 'chevron-left', act: () => send('move_project', { id: p.id, index: i - 1 }) },
      !p.archived && i < active.length - 1 && { label: 'Move down', icon: 'chevron-right', act: () => send('move_project', { id: p.id, index: i + 1 }) },
      { label: 'Name, key, and icon…', icon: 'pencil', act: () => openProjectSheet(p) },
      p.archived ? { label: 'Restore', icon: 'archive-restore', act: () => send('set_project_archived', { id: p.id, archived: false }) } : { label: 'Archive', icon: 'archive', act: () => archiveProject(p) },
      '-',
      { label: 'Delete…', icon: 'trash-2', danger: true, act: () => deleteProject(p) },
    ].filter(Boolean));
  },
};

let suppressClick = false;
document.addEventListener('click', (e) => {
  if (suppressClick) { suppressClick = false; e.preventDefault(); e.stopPropagation(); return; }
  const el = e.target.closest('[data-act]');
  if (!el) return;
  const fn = A[el.dataset.act];
  if (!fn) return;
  if (el.tagName === 'BUTTON' || el.tagName === 'A') e.preventDefault();
  fn(el, e);
}, true);

/* ---------- Typing and changing fields ---------- */

document.addEventListener('input', (e) => {
  const el = e.target;
  const kind = el.dataset.input;
  if (!kind) return;
  const v = el.value;
  switch (kind) {
    case 'title': autosize(el); clearTimeout(titleTimer); titleTimer = setTimeout(saveTitle, 2000); break;
    case 'notes': autosize(el); clearTimeout(notesTimer); notesTimer = setTimeout(saveNotes, 2000); break;
    case 'search': searchInput(v); break;
    case 'today-add': view.todayQuery = v; patch($('#today-results'), todayResults()); break;
    case 'draft-title': overlay.draft.title = v; break;
    case 'log': if (view.task) logDraft(view.task)[el.dataset.k] = v; break;
    case 'draft-notes': overlay.draft.notes = v; break;
    case 'ask': overlay.value = v; break;
    case 'ev': overlay.o[el.dataset.k] = v; refreshEvent(); break;
    case 'acc': overlay.f[el.dataset.k] = v; break;
    case 'share-name': overlay.draft.name = v; break;
    case 'proj-name': overlay.draft.name = v; break;
    case 'proj-key': overlay.draft.key = v.toUpperCase(); break;
    case 'proj-emoji': if (v.trim()) { overlay.draft.icon = [...v.trim()].slice(0, 2).join(''); const g = $('#overlay .sheet-head .glyph'); if (g) g.outerHTML = glyph(overlay.draft, true); } break;
    case 'theme-color': { const p = project(); const colors = p.theme_colors.length ? [...p.theme_colors] : [TOKEN_HEX[p.color] || TOKEN_HEX.indigo]; colors[Number(el.dataset.i)] = v.toUpperCase(); p.theme_colors = colors; applyTheme(p); break; }
    case 'theme-intensity': { const p = project(); p.theme_intensity = Number(v); applyTheme(p); break; }
    case 'theme-grain': { const p = project(); p.theme_grain = Number(v); applyTheme(p); break; }
  }
});
document.addEventListener('change', (e) => {
  const el = e.target;
  if (overlay?.kind === 'markdown' && markdownChange(el)) return;
  if (overlay?.kind === 'calexp' && calendarExportChange(el)) return;
  if (overlay?.kind === 'event' && el.dataset.change === 'ev') { overlay.o[el.dataset.k] = el.type === 'checkbox' ? el.checked : el.value; refreshEvent(); return; }
  if (overlay?.kind === 'settings' && reminderChange(el)) return;
  switch (el.dataset.change) {
    case 'due': updateTask(view.task, { due_date: el.value || null }); break;
    case 'estimate': saveEstimate(el); break;
    case 'ts-from': timeView().from = el.value; render(); break;
    case 'ts-to': timeView().to = el.value; render(); break;
    case 'draft-due': overlay.draft.due_date = el.value; break;
    case 'toggle': setSetting(el.dataset.k, el.checked); break;
    case 'share-done': overlay.draft.done = el.checked; break;
    case 'share-field': { const f = overlay.draft.fields; const i = f.indexOf(el.dataset.k); if (el.checked && i < 0) f.push(el.dataset.k); if (!el.checked && i >= 0) f.splice(i, 1); break; }
  }
});
document.addEventListener('focusout', (e) => {
  const kind = e.target.dataset?.input;
  if (kind === 'title') saveTitle();
  if (kind === 'notes') {
    saveNotes();
    // Leaving the notes shows them formatted, unless focus moved to a menu for the same task.
    setTimeout(() => { if (!$('#panel').contains(document.activeElement)) { editingNotes = false; renderPanel(); } }, 120);
  }
});

/* ================= Time tracking ================= */

// Time entries live on the server (`time` in the state). One timer runs at a time: an entry with no
// end. Lengths read like the core's: `1h 30m`, `90m`, `1:30`, `1.5h`.
const fmtMin = (m) => { m = Math.max(0, Math.round(m)); const h = Math.floor(m / 60), r = m % 60; return h ? (r ? `${h}h ${r}m` : `${h}h`) : `${r}m`; };
const entryMinutes = (e, now = Date.now()) => Math.floor((Math.max(e.ended_at ?? now, e.started_at) - e.started_at + 30000) / 60000);
const clockOf = (ms) => { const d = new Date(ms); return `${pad(d.getHours())}:${pad(d.getMinutes())}`; };
const hms = (ms) => { const s = Math.max(0, Math.floor(ms / 1000)); return `${Math.floor(s / 3600)}:${pad(Math.floor(s / 60) % 60)}:${pad(s % 60)}`; };
const LONG_TIMER_MINUTES = 4 * 60;

// Same rules as `parse_minutes` in core/src/time.rs.
function parseMinutes(text) {
  const bad = () => new Error(`'${text.trim()}' is not a length of time like 1h 30m, 90m, or 1:30.`);
  const clean = text.trim().toLowerCase();
  if (!clean) throw bad();
  const colon = clean.indexOf(':');
  if (colon >= 0) {
    const h = clean.slice(0, colon).trim(), m = clean.slice(colon + 1).trim();
    if (!/^\d+$/.test(h) || !/^\d+$/.test(m) || Number(m) >= 60) throw bad();
    return Number(h) * 60 + Number(m);
  }
  const parts = [];
  let number = '', unit = '';
  for (const c of clean + ' ') {
    if (/[0-9.]/.test(c)) { if (unit) { parts.push([number, unit]); number = ''; unit = ''; } number += c; }
    else if (/\p{L}/u.test(c)) unit += c;
    else if (!(/\s/.test(c) || c === ',')) throw bad();
  }
  if (number || unit) parts.push([number, unit]);
  let total = 0;
  parts.forEach(([n, u], i) => {
    if (!/^(\d+\.?\d*|\.\d+)$/.test(n)) throw bad();
    const factor = ['h', 'hr', 'hrs', 'hour', 'hours'].includes(u) ? 60 : ['m', 'min', 'mins', 'minute', 'minutes'].includes(u) ? 1 : u === '' && i === parts.length - 1 ? 1 : null;
    if (factor == null) throw bad();
    total += Number(n) * factor;
  });
  return Math.round(total);
}

function indexTime() {
  I.timeByTask = new Map();
  for (const e of D.time || []) {
    if (!I.timeByTask.has(e.task_id)) I.timeByTask.set(e.task_id, []);
    I.timeByTask.get(e.task_id).push(e);
  }
  for (const list of I.timeByTask.values()) list.sort((a, b) => b.started_at - a.started_at);
  I.running = (D.time || []).find((e) => e.ended_at == null && I.task.has(e.task_id)) || null;
}
const entriesOf = (id) => I.timeByTask?.get(id) || [];
const minutesOf = (id, now = Date.now()) => entriesOf(id).reduce((n, e) => n + entryMinutes(e, now), 0);
// Minutes of the work item's finished entries: a running timer adds to these as it ticks.
const doneMinutesOf = (id) => entriesOf(id).filter((e) => e.ended_at != null).reduce((n, e) => n + entryMinutes(e), 0);
const isTiming = (id) => I.running?.task_id === id;

function timeChip(t) {
  const minutes = minutesOf(t.id), est = t.estimate_minutes;
  if (!minutes && !est && !isTiming(t.id)) return '';
  const over = est && minutes > est;
  const running = isTiming(t.id);
  const text = running ? `<span data-tick="${I.running.started_at}" data-base="${doneMinutesOf(t.id)}" data-est="${est || ''}">${fmtMin(minutes)}${est ? ` / ${fmtMin(est)}` : ''}</span>` : `<span>${fmtMin(minutes)}${est ? ` / ${fmtMin(est)}` : ''}</span>`;
  return `<span class="chip ${running ? 'timing' : ''} ${over ? 'overdue' : ''}" title="${running ? 'Timer running' : 'Time logged'}${est ? ` of an estimate of ${fmtMin(est)}` : ''}">${ic(running ? 'timer' : 'clock', 's11')}${text}</span>`;
}

function setRunningLocally(taskId) {
  const now = Date.now();
  D.time = (D.time || []).map((e) => (e.ended_at == null ? { ...e, ended_at: now } : e));
  if (taskId) D.time.push({ id: `local-${now}`, task_id: taskId, started_at: now, ended_at: null, note: '' });
  indexTime();
}
async function startTimer(id) {
  const t = I.task.get(id);
  if (!t) return;
  setRunningLocally(id);
  render();
  if (await api('start_timer', { task_id: id }).catch(() => null)) toast(`Timer started on ${ref(t)}`);
  load();
}
async function stopTimer() {
  const running = I.running;
  if (!running) return;
  setRunningLocally(null);
  render();
  const stopped = await api('stop_timer').catch(() => null);
  if (stopped) toast(`Stopped: ${fmtMin(entryMinutes(stopped))} on ${ref(I.task.get(stopped.task_id) || { project_id: '', number: '' })}`);
  load();
}
const toggleTimer = (id) => (isTiming(id) ? stopTimer() : startTimer(id));

// The running timer counts up every second without a full render; a long one asks once.
let warnedTimer = null;
setInterval(() => {
  if (!D || !I.running) return;
  const now = Date.now();
  for (const el of $$('[data-tick]')) {
    const since = Number(el.dataset.tick);
    if (el.dataset.clock !== undefined) { el.textContent = hms(now - since); continue; }
    const minutes = Number(el.dataset.base || 0) + entryMinutes({ started_at: since, ended_at: null }, now);
    el.textContent = `${fmtMin(minutes)}${el.dataset.est ? ` / ${fmtMin(Number(el.dataset.est))}` : ''}`;
  }
  const r = I.running;
  if (entryMinutes(r, now) >= LONG_TIMER_MINUTES && warnedTimer !== r.id) {
    warnedTimer = r.id;
    const t = I.task.get(r.task_id);
    toast(`The timer on ${t ? ref(t) : 'a work item'} has run ${fmtMin(entryMinutes(r, now))}. Still on it?`);
    if (window.Notification?.permission === 'granted') new Notification('Still working?', { body: `The timer on ${t ? `${ref(t)} ${t.title}` : 'a work item'} has run ${fmtMin(entryMinutes(r, now))}.` });
  }
}, 1000);

function timerRowHTML() {
  const r = I.running;
  const t = r && I.task.get(r.task_id);
  if (!t) return '';
  return `<div class="row timer-row" title="Timer running on ${esc(ref(t))}">${ic('timer')}<button class="label" data-act="task" data-id="${t.id}"><b>${esc(ref(t))}</b> ${esc(t.title)}</button><span class="clock" data-tick="${r.started_at}" data-clock>${hms(Date.now() - r.started_at)}</span><button class="btn bare round small" data-act="timer-stop" title="Stop the timer">${ic('square', 's11')}</button></div>`;
}

// The panel's time section: estimate, total, timer, and the log.
function panelTimeProps(t) {
  const minutes = minutesOf(t.id), est = t.estimate_minutes, running = isTiming(t.id);
  const total = running ? `<span data-tick="${I.running.started_at}" data-base="${doneMinutesOf(t.id)}" data-est="${est || ''}">${fmtMin(minutes)}${est ? ` / ${fmtMin(est)}` : ''}</span>` : `${minutes || est ? `${fmtMin(minutes)}${est ? ` / ${fmtMin(est)}` : ''}` : 'None yet'}`;
  return `
      <span class="k">Estimate</span><input class="prop est-input ${est ? '' : 'placeholder'}" data-change="estimate" data-keep="estimate" value="${est ? fmtMin(est) : ''}" placeholder="None (like 2h 30m)" aria-label="Estimate">
      <span class="k">Time</span><span class="time-prop"><span class="${minutes || est ? '' : 'placeholder'}">${total}</span><button class="btn small ${running ? 'primary' : ''}" data-act="timer-toggle">${ic(running ? 'square' : 'play', 's11')}${running ? 'Stop' : 'Start'}</button></span>
      ${est ? `<span></span><div class="progress time-progress ${minutes > est ? 'over' : ''}"><i style="width:${Math.min(100, (100 * minutes) / est)}%"></i></div>` : ''}`;
}
function panelTimeLog(t) {
  const rows = entriesOf(t.id).map((e) => `<div class="log-row ${e.ended_at == null ? 'running' : ''}">
      <span class="d">${shortDay(dayString(new Date(e.started_at)))}</span><span class="c">${clockOf(e.started_at)} – ${e.ended_at == null ? 'now' : clockOf(e.ended_at)}</span>
      <b>${e.ended_at == null ? `<span data-tick="${e.started_at}" data-base="0">${fmtMin(entryMinutes(e))}</span>` : fmtMin(entryMinutes(e))}</b><span class="n" title="${esc(e.note)}">${esc(e.note)}</span>
      ${e.ended_at == null ? '' : `<button class="btn bare round small" data-act="time-delete" data-id="${e.id}" title="Delete this entry">${ic('x', 's11')}</button>`}</div>`).join('');
  return `<div class="formlabel" style="margin:18px 0 6px">Time log</div>
    <div class="log-form"><input class="field" data-input="log" data-k="length" id="log-length" value="${esc(logDraft(t.id).length)}" placeholder="1h 30m" aria-label="Length"><input class="field" type="date" data-input="log" data-k="day" id="log-day" value="${esc(logDraft(t.id).day)}" max="${today()}" aria-label="Day"><input class="field" data-input="log" data-k="note" id="log-note" value="${esc(logDraft(t.id).note)}" placeholder="Note" aria-label="Note"><button class="btn" data-act="time-log">Log</button></div>
    <div class="log">${rows || '<div class="log-empty">No time logged. Start the timer, or log time you spent.</div>'}</div>`;
}
// What's typed in the log form, kept while the panel redraws.
let logDrafts = { id: null };
function logDraft(id) {
  if (logDrafts.id !== id) logDrafts = { id, length: '', day: today(), note: '' };
  return logDrafts;
}
async function logTime() {
  const t = I.task.get(view.task);
  const lengthEl = $('#log-length'), dayEl = $('#log-day'), noteEl = $('#log-note');
  if (!t || !lengthEl) return;
  let minutes;
  try { minutes = parseMinutes(lengthEl.value); } catch (e) { toast(e.message, true); lengthEl.focus(); return; }
  if (minutes <= 0) { toast('Log a length longer than 0 minutes.', true); return; }
  const day = dayEl.value || today();
  // Today's time ends now; an earlier day's starts at 09:00.
  let started, ended;
  if (day >= today()) { ended = Date.now(); started = ended - minutes * 60000; }
  else { const d = parseDay(day); d.setHours(9, 0, 0, 0); started = d.getTime(); ended = started + minutes * 60000; }
  const saved = await api('save_time_entry', { entry: { id: '', task_id: t.id, started_at: started, ended_at: ended, note: noteEl.value.trim() } }).catch(() => null);
  if (!saved) return;
  lengthEl.value = ''; noteEl.value = '';
  logDrafts = { id: null };
  toast(`Logged ${fmtMin(minutes)} on ${ref(t)}`);
  load();
}
async function deleteTimeEntry(id) {
  const e = (D.time || []).find((x) => x.id === id);
  if (!e || !(await confirmDelete('Delete this time entry?', `${fmtMin(entryMinutes(e))} on ${shortDay(dayString(new Date(e.started_at)))} goes for good.`))) return;
  D.time = D.time.filter((x) => x.id !== id);
  indexTime();
  render();
  await api('delete_time_entry', { id }).catch(() => null);
  load();
}
function saveEstimate(el) {
  const t = I.task.get(view.task);
  if (!t) return;
  const text = el.value.trim();
  let minutes = null;
  if (text) {
    try { minutes = parseMinutes(text); } catch (e) { toast(e.message, true); el.value = t.estimate_minutes ? fmtMin(t.estimate_minutes) : ''; return; }
    if (minutes <= 0) minutes = null;
  }
  if (minutes !== (t.estimate_minutes ?? null)) updateTask(t.id, { estimate_minutes: minutes });
  else el.value = minutes ? fmtMin(minutes) : '';
}

/* ---------- Time page: the project's timesheet ---------- */

const TS_RANGES = [['today', 'Today'], ['this_week', 'This week'], ['last_week', 'Last week'], ['this_month', 'This month'], ['last_month', 'Last month'], ['all', 'All'], ['custom', 'Custom']];
const timeView = () => (view.time ||= { range: 'this_week', group: 'task', from: '', to: '' });
// The range's first and last day, both included; empty for no limit. Weeks start on Monday.
function timeSpan(v = timeView()) {
  const t = parseDay(today());
  const monday = dayAdd(today(), -((t.getDay() + 6) % 7));
  const first = new Date(t.getFullYear(), t.getMonth(), 1);
  switch (v.range) {
    case 'today': return [today(), today()];
    case 'this_week': return [monday, dayAdd(monday, 6)];
    case 'last_week': return [dayAdd(monday, -7), dayAdd(monday, -1)];
    case 'this_month': return [dayString(first), dayString(new Date(t.getFullYear(), t.getMonth() + 1, 0))];
    case 'last_month': return [dayString(new Date(t.getFullYear(), t.getMonth() - 1, 1)), dayString(new Date(t.getFullYear(), t.getMonth(), 0))];
    case 'custom': return [v.from, v.to];
    default: return ['', ''];
  }
}
function spanText([from, to]) {
  if (!from && !to) return 'All time';
  if (from === to) return shortDay(from);
  return `${from ? shortDay(from) : 'The start'} – ${to ? shortDay(to) : 'now'}`;
}
function timesheetEntries(pid, [from, to]) {
  return (D.time || []).filter((e) => {
    const t = I.task.get(e.task_id);
    if (!t || t.project_id !== pid) return false;
    const day = dayString(new Date(e.started_at));
    return (!from || day >= from) && (!to || day <= to);
  }).sort((a, b) => a.started_at - b.started_at);
}
function timeHTML(p) {
  const v = timeView(), span = timeSpan(v);
  const entries = timesheetEntries(p.id, span);
  const total = entries.reduce((n, e) => n + entryMinutes(e), 0);
  const seg = (act, options, value) => `<div class="seg wrap">${options.map(([k, label]) => `<button class="${value === k ? 'on' : ''}" data-act="${act}" data-v="${k}">${label}</button>`).join('')}</div>`;
  const entryRow = (e, withRef) => {
    const t = I.task.get(e.task_id);
    return `<div class="log-row ${e.ended_at == null ? 'running' : ''}"><span class="d">${shortDay(dayString(new Date(e.started_at)))}</span><span class="c">${clockOf(e.started_at)} – ${e.ended_at == null ? 'now' : clockOf(e.ended_at)}</span><b>${fmtMin(entryMinutes(e))}</b>
      ${withRef ? `<button class="ts-ref" data-act="task" data-id="${t.id}">${esc(ref(t))} ${esc(t.title)}</button>` : ''}<span class="n" title="${esc(e.note)}">${esc(e.note)}</span>
      ${e.ended_at == null ? '' : `<button class="btn bare round small" data-act="time-delete" data-id="${e.id}" title="Delete this entry">${ic('x', 's11')}</button>`}</div>`;
  };
  const sum = (list) => list.reduce((n, e) => n + entryMinutes(e), 0);
  let groups = '';
  if (v.group === 'module') {
    const keys = [...new Set(entries.map((e) => I.task.get(e.task_id).module_id || ''))];
    const order = modulesOf(p.id).map((m) => m.id);
    keys.sort((a, b) => (a === '' ? 1 : b === '' ? -1 : order.indexOf(a) - order.indexOf(b)));
    groups = keys.map((k) => {
      const list = entries.filter((e) => (I.task.get(e.task_id).module_id || '') === k);
      const name = k ? I.module.get(k)?.name || 'Module' : 'No module';
      return `<div class="ts-group"><div class="ts-head">${ic(k ? 'package' : 'ban', 's13')}<span class="t">${esc(name)}</span><span class="m">${fmtMin(sum(list))}</span></div>${list.map((e) => entryRow(e, true)).join('')}</div>`;
    }).join('');
  } else {
    const ids = [...new Set(entries.map((e) => e.task_id))];
    groups = ids.map((id) => {
      const t = I.task.get(id), list = entries.filter((e) => e.task_id === id);
      return `<div class="ts-group"><div class="ts-head">${kindIcon(t.kind)}<button class="t" data-act="task" data-id="${t.id}"><span class="ref">${esc(ref(t))}</span> ${esc(t.title)}</button><span class="m">${fmtMin(sum(list))}${t.estimate_minutes ? ` of ${fmtMin(t.estimate_minutes)}` : ''}</span></div>${list.map((e) => entryRow(e, false)).join('')}</div>`;
    }).join('');
  }
  const has = entries.length > 0;
  return pageHead(`Timesheet`, `
      <button class="btn" data-act="ts-copy" ${has ? '' : 'disabled'}>${ic('copy', 's13')}Copy</button>
      <button class="btn" data-act="ts-save" data-v="markdown" ${has ? '' : 'disabled'}>${ic('file-text', 's13')}Markdown</button>
      <button class="btn primary" data-act="ts-save" data-v="csv" ${has ? '' : 'disabled'}>${ic('download', 's13')}CSV</button>`) +
    `<div class="content" data-scroll="time-${p.id}"><div class="home timesheet">
      <p class="sub">${spanText(span)} · ${fmtMin(total)}${entries.length ? ` in ${entries.length} ${entries.length === 1 ? 'entry' : 'entries'}` : ''}</p>
      <div class="ts-controls">${seg('ts-range', TS_RANGES, v.range)}${seg('ts-group', [['task', 'By work item'], ['module', 'By module']], v.group)}</div>
      ${v.range === 'custom' ? `<div class="md-dates ts-dates"><input type="date" class="field" value="${esc(v.from)}" data-change="ts-from" aria-label="From"><span>–</span><input type="date" class="field" value="${esc(v.to)}" data-change="ts-to" aria-label="To"></div>` : ''}
      ${has ? `<div class="box ts-box">${groups}</div>` : emptyState('clock', 'No time in this range', 'Start a timer from a work item’s panel, or log time you spent there.')}
    </div></div>`;
}
async function timesheetText(format) {
  const v = timeView(), [from, to] = timeSpan(v);
  const options = { from, to, range: '', today: today(), group_by: v.group, format, utc_offset_minutes: -new Date().getTimezoneOffset(), module_ids: [] };
  const answer = await api('timesheet', { project_id: view.project, options }).catch(() => null);
  return answer?.text ?? null;
}
function download(name, text, type) {
  const blob = text instanceof Blob ? text : new Blob([text], { type });
  return saveFiles([new File([blob], name, { type: blob.type || type })]);
}
// Files to keep: on a phone through the share sheet (Save to Files, Drive, …), else as downloads.
// Call it straight from a tap: phones refuse to share once other work came in between. Resolves to
// false when the person cancelled the share sheet.
function saveFiles(files) {
  const plain = () => {
    for (const file of files) {
      const a = document.createElement('a');
      a.href = URL.createObjectURL(file);
      a.download = file.name;
      document.body.append(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(a.href), 60000);
    }
    return true;
  };
  if (phone() && navigator.canShare?.({ files })) {
    return navigator.share({ files }).then(() => true, (e) => (e?.name === 'AbortError' ? false : plain()));
  }
  return Promise.resolve(plain());
}
const fileSafe = (s) => s.replace(/[\\/:*?"<>|]/g, '').trim() || 'OpenBoard';

/* ---------- Calendar ---------- */

const MONTH_NAMES = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
const WEEKDAY_NAMES = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
const calMonth = () => view.calMonth || today().slice(0, 7);
function shiftMonth(month, n) {
  const [y, m] = month.split('-').map(Number);
  const d = new Date(y, m - 1 + n, 1);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}`;
}
const monthTitle = (month) => { const [y, m] = month.split('-').map(Number); return `${MONTH_NAMES[m - 1]} ${y}`; };
// The work items the calendar shows: one project's, or every active project's.
function calendarTasks(pid) {
  const list = pid ? tasksOf(pid) : D.tasks.filter((t) => I.project.get(t.project_id) && !I.project.get(t.project_id).archived);
  return list.filter((t) => settings.calendarDone !== false || t.status !== 'done');
}
function calItem(t, all) {
  const p = I.project.get(t.project_id);
  const color = all ? tokenVar(p?.color) : tokenVar(KIND_COLOR[t.kind]);
  return `<div class="cal-item ${t.status === 'done' ? 'done' : ''} ${view.task === t.id ? 'on' : ''} ${isTiming(t.id) ? 'timing' : ''}" data-act="task" data-id="${t.id}" data-task="${t.id}" style="--c:${color}" title="${esc(ref(t))} ${esc(t.title)}${all && p ? ` · ${esc(p.name)}` : ''}">
    <span class="bar"></span>${settings.showTaskID ? `<span class="ref">${esc(ref(t))}</span>` : ''}<span class="t">${esc(t.title)}</span>${t.status === 'done' ? ic('check', 's11') : isTiming(t.id) ? ic('timer', 's11') : ''}</div>`;
}
function calendarHTML(pid) {
  const all = !pid;
  const month = calMonth();
  const [y, m] = month.split('-').map(Number);
  const first = new Date(y, m - 1, 1);
  const start = dayAdd(dayString(first), -((first.getDay() + 6) % 7));
  const daysIn = new Date(y, m, 0).getDate();
  const weeks = Math.ceil(((first.getDay() + 6) % 7 + daysIn) / 7);
  const tasks = calendarTasks(pid);
  const byDay = new Map();
  for (const t of tasks) if (isDay(t.due_date)) { if (!byDay.has(t.due_date)) byDay.set(t.due_date, []); byDay.get(t.due_date).push(t); }
  const rank = (a, b) => (a.status === 'done') - (b.status === 'done') || PRIO_RANK[b.priority] - PRIO_RANK[a.priority] || a.created_at - b.created_at;
  const cells = [];
  for (let i = 0; i < weeks * 7; i++) {
    const day = dayAdd(start, i);
    const items = (byDay.get(day) || []).sort(rank);
    const outside = day.slice(0, 7) !== month;
    const isToday = day === today();
    const late = !outside && day < today() && items.some((t) => t.status !== 'done');
    cells.push(`<div class="cal-day ${outside ? 'out' : ''} ${isToday ? 'today' : ''} ${i % 7 >= 5 ? 'weekend' : ''}" data-drop-day="${day}">
      <div class="num ${late ? 'late' : ''}"><span>${Number(day.slice(8))}</span></div>
      <div class="items">${items.map((t) => calItem(t, all)).join('')}</div></div>`);
  }
  const side = (title, key, list, hint) => `<div class="cal-list" data-drop-day="${key}"><div class="cal-list-head"><span>${title}</span><span class="n">${list.length || ''}</span></div>
    <div class="items">${list.sort(rank).map((t) => calItem(t, all)).join('') || `<div class="cal-hint">${hint}</div>`}</div></div>`;
  const tbd = tasks.filter((t) => t.due_date === TBD);
  const undated = tasks.filter((t) => !t.due_date && t.status !== 'done');
  const due = tasks.filter((t) => isDay(t.due_date) && t.due_date.slice(0, 7) === month);
  const legend = all ? `<div class="cal-legend">${I.active.map((p) => `<span><i style="background:${tokenVar(p.color)}"></i>${esc(p.name)}</span>`).join('')}</div>` : '';
  return pageHead(`${all ? `${ic('calendar', 's17')} ` : ''}${monthTitle(month)}`, `
      <span class="cal-count desktop-only">${due.length ? `${plural(due.length, 'item')} due` : ''}</span>
      <button class="btn ${settings.calendarDone !== false ? 'on-tint' : ''}" data-act="cal-done" title="Show done work items">${ic('circle-check-big', 's13')}<span class="desktop-only">Done items</span></button>
      <button class="btn bare round" data-act="cal-shift" data-v="-1" title="Month before">${ic('chevron-left')}</button>
      <button class="btn small" data-act="cal-shift" data-v="0" ${month === today().slice(0, 7) ? 'disabled' : ''}>Today</button>
      <button class="btn bare round" data-act="cal-shift" data-v="1" title="Next month">${ic('chevron-right')}</button>
      <button class="btn" data-act="cal-export" title="Export the month">${ic('download', 's13')}<span class="desktop-only">Export</span></button>`) +
    `${legend}<div class="content cal-wrap" data-scroll="cal-${pid || 'all'}">
      <div class="cal">
        <div class="cal-grid" style="--weeks:${weeks}">${WEEKDAY_NAMES.map((w, i) => `<div class="cal-wd ${i >= 5 ? 'weekend' : ''}">${w}</div>`).join('')}${cells.join('')}</div>
        <div class="cal-side">${side('TBD', TBD, tbd, 'Drop here: a date still to be decided.')}${side('No due date', 'none', undated, 'Drop here to clear the date.')}</div>
      </div></div>`;
}
function setDueFromCalendar(id, key) {
  const t = I.task.get(id);
  if (!t) return;
  const due = key === 'none' ? null : key;
  if ((t.due_date || null) === due) return;
  updateTask(id, { due_date: due });
  toast(due === null ? `${ref(t)}: no due date` : due === TBD ? `${ref(t)}: due TBD` : `${ref(t)}: due ${shortDay(due)}`);
}

/* ---------- Calendar export ---------- */

// The options are CalendarExportOptions (core/src/calendar_export.rs). PDF and PNG are the printable
// page; the server sends each month as SVG.
const CX_KINDS = [['pdf', 'PDF'], ['png', 'PNG'], ['grid', 'Markdown grid'], ['agenda', 'Agenda']];
const CX_DEFAULTS = { kind: 'pdf', months: 1, include_done: true, tbd: true, undated: false, show_id: true, show_project: true, show_priority: false, show_time: false, empty_days: false, front_matter: false, landscape: true, paper: 'a4', project_ids: [] };
function cxChoices() {
  try { return { ...CX_DEFAULTS, ...JSON.parse(localStorage.getItem('openboard.calendarExport') || '{}') }; } catch { return { ...CX_DEFAULTS }; }
}
function openCalendarExport() {
  const pid = view.page === 'calendar-all' ? null : view.project;
  const o = cxChoices();
  o.project_ids = pid ? [pid] : (o.project_ids || []).filter((id) => I.active.some((p) => p.id === id));
  openOverlay('calexp', { pid, o, month: calMonth(), pages: null, text: null, error: null });
  refreshCalendarExport();
}
let cxAsked = 0;
function cxOptions(o = overlay.o) {
  const format = o.kind === 'grid' ? 'grid' : o.kind === 'agenda' ? 'agenda' : 'page';
  return { format, month: overlay.month, months: o.months, project_ids: o.project_ids, include_done: o.include_done, tbd: o.tbd, undated: o.undated, show_id: o.show_id, show_project: o.show_project, show_priority: o.show_priority, show_time: o.show_time, empty_days: o.empty_days, front_matter: o.front_matter, heading_level: 1, landscape: o.landscape, paper: o.paper, today: today() };
}
async function refreshCalendarExport() {
  if (overlay?.kind !== 'calexp') return;
  const o = overlay.o;
  if (!overlay.pid) localStorage.setItem('openboard.calendarExport', JSON.stringify(o));
  else localStorage.setItem('openboard.calendarExport', JSON.stringify({ ...o, project_ids: cxChoices().project_ids }));
  const asked = ++cxAsked;
  const answer = await api('calendar_export', { options: cxOptions() }).then((a) => ({ a })).catch((e) => ({ e }));
  if (asked !== cxAsked || overlay?.kind !== 'calexp') return;
  overlay.error = answer.e ? answer.e.message || 'The server can’t be reached.' : null;
  const pages = answer.a?.pages || [];
  const page = o.kind === 'pdf' || o.kind === 'png';
  overlay.pages = page ? pages : null;
  overlay.text = page ? null : pages[0] ?? '';
  overlay.files = null;
  renderOverlay();
  if (page && pages.length) prepareCalendarFiles(asked);
}
// The PDF or PNGs, made while the preview shows, so Save hands them over at once.
async function prepareCalendarFiles(asked) {
  const c = overlay, o = c.o;
  const scope = c.pid ? I.project.get(c.pid)?.name || 'Calendar' : 'Calendar';
  try {
    let files;
    if (o.kind === 'pdf') {
      const pages = [];
      for (const svg of c.pages) pages.push(await svgJPEG(svg));
      const stem = fileSafe(`${scope} ${c.month}${o.months > 1 ? `+${o.months - 1}` : ''}`);
      files = [new File([pdfOfImages(pages)], `${stem}.pdf`, { type: 'application/pdf' })];
    } else {
      files = [];
      for (let i = 0; i < c.pages.length; i++) files.push(new File([await svgPNG(c.pages[i])], `${fileSafe(`${scope} ${shiftMonth(c.month, i)}`)}.png`, { type: 'image/png' }));
    }
    if (asked !== cxAsked || overlay !== c) return;
    c.files = files;
  } catch (e) {
    if (asked !== cxAsked || overlay !== c) return;
    c.error = e.message || 'The pages couldn’t be drawn.';
  }
  renderOverlay();
}
const svgURL = (svg) => `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
function calendarExportHTML() {
  const o = overlay.o, c = overlay;
  const seg = (act, options, value) => `<div class="seg wrap">${options.map(([v, label]) => `<button class="${String(value) === String(v) ? 'on' : ''}" data-act="${act}" data-v="${v}">${label}</button>`).join('')}</div>`;
  const box = (k, label, checked) => `<label class="check"><input type="checkbox" ${checked ? 'checked' : ''} data-change="cx-option" data-k="${k}">${esc(label)}</label>`;
  const page = o.kind === 'pdf' || o.kind === 'png';
  const markdown = !page;
  const all = !c.pid;
  const picked = (id) => !o.project_ids.length || o.project_ids.includes(id);
  const projects = all ? `<div class="settings-group"><div class="formline acc-form"><span>Projects</span><div class="checks">${I.active.map((p) => `<label class="check"><input type="checkbox" ${picked(p.id) ? 'checked' : ''} data-change="cx-project" data-k="${p.id}">${esc(p.name)}</label>`).join('')}</div></div></div>` : '';
  const months = o.months > 1 ? `${monthTitle(c.month)} – ${monthTitle(shiftMonth(c.month, o.months - 1))}` : monthTitle(c.month);
  const preview = c.error ? `<p class="hint" style="color:var(--red)">${esc(c.error)}</p>`
    : page ? (c.pages == null ? '<p class="hint">Loading…</p>' : `<div class="cx-pages">${c.pages.map((svg) => `<img class="cx-page" src="${svgURL(svg)}" alt="">`).join('')}</div>`)
    : c.text == null ? '<p class="hint">Loading…</p>' : `<pre class="md-text">${esc(c.text)}</pre>`;
  const ext = o.kind === 'pdf' ? 'PDF' : o.kind === 'png' ? (c.pages?.length > 1 ? `${c.pages.length} PNGs` : 'PNG') : '.md';
  return `<div class="sheet md-sheet" role="dialog" aria-label="Export the calendar">
    <div class="sheet-head">${ic('calendar')}<h2>Export the calendar · ${esc(months)}</h2><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="md-columns">
      <div class="sheet-body md-options">
        <div class="settings-group">
          <div class="formline md-line"><span class="k">Format</span>${seg('cx-kind', CX_KINDS, o.kind)}</div>
          <div class="formline md-line"><span class="k">Months</span>${seg('cx-months', [[1, '1 month'], [2, '2 months'], [3, '3 months'], [6, '6 months']], o.months)}</div>
          ${page ? `<div class="formline md-line"><span class="k">Page</span><span class="cx-row">${seg('cx-orient', [['landscape', 'Landscape'], ['portrait', 'Portrait']], o.landscape ? 'landscape' : 'portrait')}${seg('cx-paper', [['a4', 'A4'], ['letter', 'Letter']], o.paper)}</span></div>` : ''}
        </div>
        ${projects}
        <div class="settings-group"><div class="formline acc-form"><span>Include</span><div class="checks">
          ${box('include_done', 'Done items', o.include_done)}${box('tbd', 'TBD list', o.tbd)}${box('undated', 'No due date list', o.undated)}
          ${o.kind === 'agenda' ? box('empty_days', 'Days with nothing due', o.empty_days) : ''}${markdown ? box('front_matter', 'Front matter (Obsidian)', o.front_matter) : ''}</div></div></div>
        <div class="settings-group"><div class="formline acc-form"><span>Each work item shows</span><div class="checks">
          ${box('show_id', 'ID', o.show_id)}${all ? box('show_project', page ? 'Project color' : 'Project name', o.show_project) : ''}${box('show_priority', 'Priority', o.show_priority)}${box('show_time', 'Time logged', o.show_time)}</div></div></div>
        <p class="hint">${page ? 'Each month is one page, at print resolution. On a phone, Save opens the share sheet: choose Save to Files.' : 'Markdown for Obsidian or any notes app.'}</p>
      </div>
      <div class="md-preview-col">
        <div class="md-preview-head"><span class="settings-title" style="margin:0">Preview</span><span class="grow"></span>${c.text != null ? `<span class="hint">${c.text.split('\n').length} lines</span>` : ''}</div>
        <div class="md-preview ${page ? 'cx-preview' : ''}">${preview}</div>
      </div>
    </div>
    <div class="sheet-foot">${markdown ? `<button class="btn" data-act="cx-copy" ${c.text == null ? 'disabled' : ''}>${ic('copy', 's13')}Copy</button>` : ''}<span class="grow"></span><button class="btn" data-act="close-overlay">Cancel</button><button class="btn primary" data-act="cx-save" ${(page ? c.files?.length : c.text != null) ? '' : 'disabled'}>${ic('download', 's13')}${page && c.pages?.length && !c.files && !c.error ? 'Preparing…' : `Save ${ext}`}</button></div>
  </div>`;
}
// A page's size in points, from its view box.
function svgPoints(svg) {
  const box = /viewBox="0 0 ([\d.]+) ([\d.]+)"/.exec(svg);
  return box ? [Number(box[1]), Number(box[2])] : [842, 595];
}
function svgImage(svg) {
  return new Promise((resolve, reject) => { const img = new Image(); img.onload = () => resolve(img); img.onerror = () => reject(new Error('The page couldn’t be drawn.')); img.src = svgURL(svg); });
}
// A page drawn at print resolution (200 dpi), like the desktop app.
async function svgCanvas(svg) {
  const [w, h] = svgPoints(svg);
  const scale = 200 / 72;
  const canvas = document.createElement('canvas');
  canvas.width = Math.round(w * scale); canvas.height = Math.round(h * scale);
  const g = canvas.getContext('2d');
  g.fillStyle = '#fff'; g.fillRect(0, 0, canvas.width, canvas.height);
  g.drawImage(await svgImage(svg), 0, 0, canvas.width, canvas.height);
  return { canvas, w, h };
}
const canvasBlob = (canvas, type, quality) => new Promise((resolve, reject) => canvas.toBlob((b) => (b ? resolve(b) : reject(new Error('The page couldn’t be drawn.'))), type, quality));
async function svgPNG(svg) { return canvasBlob((await svgCanvas(svg)).canvas, 'image/png'); }
async function svgJPEG(svg) {
  const { canvas, w, h } = await svgCanvas(svg);
  const bytes = new Uint8Array(await (await canvasBlob(canvas, 'image/jpeg', 0.92)).arrayBuffer());
  return { w, h, pw: canvas.width, ph: canvas.height, bytes };
}
// A PDF with one JPEG per page, each filling a page of `w` × `h` points.
function pdfOfImages(pages) {
  const enc = new TextEncoder();
  const parts = [], offsets = [];
  let length = 0;
  const add = (x) => { const b = typeof x === 'string' ? enc.encode(x) : x; parts.push(b); length += b.length; };
  const object = (n, ...body) => { offsets[n - 1] = length; add(`${n} 0 obj\n`); body.forEach(add); add('\nendobj\n'); };
  add(new Uint8Array([0x25, 0x50, 0x44, 0x46, 0x2d, 0x31, 0x2e, 0x34, 0x0a, 0x25, 0xe2, 0xe3, 0xcf, 0xd3, 0x0a])); // %PDF-1.4 and a binary line
  object(1, '<< /Type /Catalog /Pages 2 0 R >>');
  object(2, `<< /Type /Pages /Kids [${pages.map((_, i) => `${3 + i * 3} 0 R`).join(' ')}] /Count ${pages.length} >>`);
  pages.forEach((p, i) => {
    const [page, content, image] = [3 + i * 3, 4 + i * 3, 5 + i * 3];
    const w = p.w.toFixed(2), h = p.h.toFixed(2);
    object(page, `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${w} ${h}] /Resources << /XObject << /Im0 ${image} 0 R >> >> /Contents ${content} 0 R >>`);
    const draw = `q ${w} 0 0 ${h} 0 0 cm /Im0 Do Q`;
    object(content, `<< /Length ${draw.length} >>\nstream\n${draw}\nendstream`);
    object(image, `<< /Type /XObject /Subtype /Image /Width ${p.pw} /Height ${p.ph} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length ${p.bytes.length} >>\nstream\n`, p.bytes, '\nendstream');
  });
  const xref = length;
  add(`xref\n0 ${offsets.length + 1}\n0000000000 65535 f \n${offsets.map((o) => `${String(o).padStart(10, '0')} 00000 n \n`).join('')}`);
  add(`trailer\n<< /Size ${offsets.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`);
  return new Blob(parts, { type: 'application/pdf' });
}
const calendarExportActions = {
  'cx-kind': (el) => { overlay.o.kind = el.dataset.v; overlay.pages = null; overlay.text = null; overlay.files = null; renderOverlay(); refreshCalendarExport(); },
  'cx-months': (el) => { overlay.o.months = Number(el.dataset.v); refreshCalendarExport(); },
  'cx-orient': (el) => { overlay.o.landscape = el.dataset.v === 'landscape'; refreshCalendarExport(); },
  'cx-paper': (el) => { overlay.o.paper = el.dataset.v; refreshCalendarExport(); },
  'cx-copy': async () => {
    try { await navigator.clipboard.writeText(overlay.text); toast('Copied the calendar as Markdown'); } catch { toast('The browser didn’t allow copying. Save it instead.', true); }
  },
  'cx-save': async () => {
    const c = overlay, o = c.o;
    const scope = c.pid ? I.project.get(c.pid)?.name || 'Calendar' : 'Calendar';
    const stem = fileSafe(`${scope} ${c.month}${o.months > 1 ? `+${o.months - 1}` : ''}`);
    // No awaiting before saveFiles: a phone allows sharing only straight after the tap.
    const files = o.kind === 'pdf' || o.kind === 'png' ? c.files
      : [new File([c.text], `${stem}${o.kind === 'agenda' ? ' agenda' : ''}.md`, { type: 'text/markdown' })];
    if (!files?.length) return;
    const saved = await saveFiles(files).catch((e) => { toast(e?.message || 'That didn’t work.', true); return null; });
    if (!saved) return;
    toast(files.length > 1 ? `Saved ${files.length} files` : `Saved ${files[0].name}`);
    if (overlay === c) closeOverlay();
  },
};
function calendarExportChange(el) {
  const o = overlay.o;
  switch (el.dataset.change) {
    case 'cx-option': o[el.dataset.k] = el.checked; break;
    case 'cx-project': {
      const all = I.active.map((p) => p.id);
      let picked = o.project_ids.length ? [...o.project_ids] : all;
      picked = el.checked ? [...new Set([...picked, el.dataset.k])] : picked.filter((id) => id !== el.dataset.k);
      if (!picked.length) { el.checked = true; toast('Keep at least one project.', true); return true; }
      o.project_ids = all.every((id) => picked.includes(id)) ? [] : picked;
      break;
    }
    default: return false;
  }
  refreshCalendarExport();
  return true;
}

/* ---------- Add to calendar ---------- */

// One work item as an .ics event. The file is made while the sheet shows, so Save hands it over
// straight from the tap (a phone shares only then).
function openEvent(id) {
  const t = I.task.get(id);
  if (!t) return;
  const saved = (() => { try { return JSON.parse(localStorage.getItem('openboard.event') || '{}'); } catch { return {}; } })();
  const dated = isDay(t.due_date);
  const o = { day: dated ? t.due_date : '', when: 'all', start: saved.start || '09:00', length: t.estimate_minutes ? fmtMin(t.estimate_minutes) : '1h', reminder: saved.reminder || 'none', include_id: saved.include_id ?? true };
  openOverlay('event', { id, dated, o, text: null, name: null, error: null });
  refreshEvent();
}
let evAsked = 0;
async function refreshEvent() {
  const c = overlay;
  if (c?.kind !== 'event') return;
  const o = c.o;
  localStorage.setItem('openboard.event', JSON.stringify({ start: o.start, reminder: o.reminder, include_id: o.include_id }));
  const asked = ++evAsked;
  let minutes = 0;
  if (o.when === 'time' && o.length.trim()) {
    try { minutes = parseMinutes(o.length) || 0; } catch { minutes = null; }
    if (minutes == null) { c.error = `'${o.length}' isn’t a length. Use 45m, 1h 30m, or 1:30.`; c.text = null; renderOverlay(); return; }
  }
  const options = { day: o.day, all_day: o.when === 'all', start: o.start, minutes, reminder: o.reminder, include_id: o.include_id, link: `${location.origin}/#task=${encodeURIComponent(ref(I.task.get(c.id)) || '')}`, now: 0 };
  const answer = await api('task_event', { id: c.id, options }).then((a) => ({ a })).catch((e) => ({ e }));
  if (asked !== evAsked || overlay !== c) return;
  c.error = answer.e ? answer.e.message || 'The server can’t be reached.' : null;
  c.text = answer.a?.text ?? null;
  c.name = answer.a?.name ?? null;
  renderOverlay();
}
function eventHTML() {
  const c = overlay, o = c.o, t = I.task.get(c.id);
  if (!t) return '';
  const seg = (k, options) => `<div class="seg wrap">${options.map(([v, label]) => `<button class="${o[k] === v ? 'on' : ''}" data-act="ev-pick" data-k="${k}" data-v="${v}">${label}</button>`).join('')}</div>`;
  return `<div class="sheet ev-sheet" role="dialog" aria-label="Add to calendar">
    <div class="sheet-head">${ic('calendar-plus')}<h2>Add to calendar</h2><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="sheet-body">
      <p class="ev-title">${esc(ref(t))} ${esc(t.title)}</p>
      <div class="formrow"><label>${c.dated ? 'Day (the due date)' : 'Day'}</label><input class="field ev-day" type="date" value="${esc(o.day)}" data-change="ev" data-k="day"></div>
      <div class="formrow"><label>When</label>${seg('when', [['all', 'All day'], ['time', 'At a time']])}</div>
      ${o.when === 'time' ? `<div class="ev-row"><div class="formrow"><label>Starts</label><input class="field" type="time" value="${esc(o.start)}" data-change="ev" data-k="start"></div>
        <div class="formrow"><label>Length</label><input class="field" value="${esc(o.length)}" placeholder="1h" data-input="ev" data-k="length" data-keep="ev-length" autocomplete="off"></div></div>` : ''}
      <div class="formrow"><label>Reminder</label>${seg('reminder', [['none', 'None'], ['start', 'At start'], ['hour', '1 hour before'], ['day', '1 day before']])}</div>
      <label class="check"><input type="checkbox" ${o.include_id ? 'checked' : ''} data-change="ev" data-k="include_id">Start the title with the id</label>
      ${c.error ? `<p class="hint" style="color:var(--red)">${esc(c.error)}</p>` : `<p class="hint">The notes and a link back go in the event. Adding it again updates the same event.${phone() ? ' Save opens the share sheet: choose your calendar app.' : ''}</p>`}
    </div>
    <div class="sheet-foot"><span class="grow"></span><button class="btn" data-act="close-overlay">Cancel</button><button class="btn primary" data-act="ev-save" ${c.text ? '' : 'disabled'}>${ic('calendar-plus', 's13')}Save .ics</button></div>
  </div>`;
}
Object.assign(A, {
  'add-to-calendar': () => view.task && openEvent(view.task),
  'ev-pick': (el) => { overlay.o[el.dataset.k] = el.dataset.v; renderOverlay(); refreshEvent(); },
  'ev-save': async () => {
    const c = overlay;
    if (!c?.text) return;
    // No awaiting before saveFiles: a phone allows sharing only straight after the tap.
    const saved = await saveFiles([new File([c.text], c.name || 'event.ics', { type: 'text/calendar' })]).catch((e) => { toast(e?.message || 'That didn’t work.', true); return null; });
    if (!saved) return;
    toast(`Saved ${c.name}. Open it to add the event to your calendar.`);
    if (overlay === c) closeOverlay();
  },
});

const timeActions = {
  'timer-toggle': () => toggleTimer(view.task),
  'timer-stop': () => stopTimer(),
  'time-log': () => logTime(),
  'time-delete': (el) => deleteTimeEntry(el.dataset.id),
  'ts-range': (el) => {
    const v = timeView();
    if (el.dataset.v === 'custom' && v.range !== 'custom') { const [from, to] = timeSpan(v); v.from = from || dayAdd(today(), -6); v.to = to || today(); }
    v.range = el.dataset.v; render();
  },
  'ts-group': (el) => { timeView().group = el.dataset.v; render(); },
  'ts-copy': async () => {
    const text = await timesheetText('markdown');
    if (text == null) return;
    try { await navigator.clipboard.writeText(text); toast('Timesheet copied'); } catch { toast('The browser didn’t allow copying. Save it instead.', true); }
  },
  'ts-save': async (el) => {
    const csv = el.dataset.v === 'csv';
    const text = await timesheetText(csv ? 'csv' : 'markdown');
    if (text == null) return;
    const [from, to] = timeSpan();
    const span = from && to ? (from === to ? from : `${from} to ${to}`) : 'all time';
    download(`${fileSafe(`${project()?.name || 'Project'} timesheet ${span}`)}.${csv ? 'csv' : 'md'}`, text, csv ? 'text/csv' : 'text/markdown');
  },
  'cal-shift': (el) => { const v = Number(el.dataset.v); view.calMonth = v === 0 ? today().slice(0, 7) : shiftMonth(calMonth(), v); render(); },
  'cal-done': () => setSetting('calendarDone', settings.calendarDone === false),
  'cal-export': () => openCalendarExport(),
  ...calendarExportActions,
};
Object.assign(A, timeActions);

/* ================= Today ================= */

// The day's plan lives on the server (`today` in the state): the same plan the desktop app, agents
// and the phone reminders use. The page works it out from the state, like the core's `compose`.
const PRIO_RANK = { urgent: 4, high: 3, medium: 2, low: 1, none: 0 };
const dayAdd = (s, n) => { const d = parseDay(s); d.setDate(d.getDate() + n); return dayString(d); };
const todayDay = () => dayAdd(today(), view.todayOffset || 0);
const liveTask = (id) => { const t = I.task.get(id); return t && !t.archived_at && !I.project.get(t.project_id)?.archived ? t : null; };
const planIds = (day) => (D.today || []).filter((e) => e.day === day).sort(byOrder).map((e) => e.task_id);

function composeToday(day) {
  const planned = planIds(day).map(liveTask).filter(Boolean);
  const plannedIds = new Set(planned.map((t) => t.id));
  const open = D.tasks.filter((t) => t.status !== 'done' && liveTask(t.id) && !plannedIds.has(t.id));
  const rank = (a, b) => (a.due_date || '').localeCompare(b.due_date || '') || PRIO_RANK[b.priority] - PRIO_RANK[a.priority] || a.created_at - b.created_at;
  const due = open.filter((t) => t.due_date === day).sort(rank);
  const overdue = open.filter((t) => isDay(t.due_date) && t.due_date < day).sort(rank);
  const earlier = (D.today || []).map((e) => e.day).filter((d) => d < day).sort().pop() || '';
  const shown = new Set([...due, ...overdue].map((t) => t.id));
  const carried = earlier ? planIds(earlier).map(liveTask).filter((t) => t && t.status !== 'done' && !plannedIds.has(t.id) && !shown.has(t.id)) : [];
  return { day, planned, due, overdue, carried, carriedFrom: carried.length ? earlier : '', done: planned.filter((t) => t.status === 'done').length };
}

function todayRow(t, planned) {
  const p = I.project.get(t.project_id);
  const done = t.status === 'done';
  return `<div class="trow today-row ${done ? 'done' : ''} ${view.task === t.id ? 'on' : ''}">
    <button class="tcheck ${done ? 'on' : ''}" data-act="${planned ? 'today-check' : 'today-plan'}" data-id="${t.id}" title="${planned ? (done ? 'Done' : 'Mark done') : 'Add to the day'}">${ic(planned ? (done ? 'circle-check-big' : 'circle') : 'circle-plus')}</button>
    <button class="open" data-act="task" data-id="${t.id}">${kindIcon(t.kind)}<span class="ref">${esc(ref(t))}</span><span class="title">${esc(t.title)}</span></button>
    ${p ? `<span class="proj">${glyph(p)}${esc(p.name)}</span>` : ''}
    <span class="chips">${dueChip(t)}</span>
    ${planned && !done ? `<button class="btn bare round small" data-act="today-tomorrow" data-id="${t.id}" title="Move to the next day">${ic('arrow-right', 's13')}</button>` : ''}
    ${planned ? `<button class="btn bare round small" data-act="today-unplan" data-id="${t.id}" title="Take off the day">${ic('x', 's13')}</button>` : ''}
  </div>`;
}

function todayResults() {
  const q = (view.todayQuery || '').trim().toLowerCase();
  if (!q) return '';
  const planned = new Set(planIds(todayDay()));
  const words = q.split(/\s+/);
  const hits = D.tasks.filter((t) => t.status !== 'done' && liveTask(t.id) && !planned.has(t.id))
    .filter((t) => { const hay = `${ref(t)} ${t.title} ${t.notes}`.toLowerCase(); return words.every((w) => hay.includes(w)); })
    .slice(0, 8);
  return hits.length ? hits.map((t) => todayRow(t, false)).join('') : `<div class="trow" style="color:var(--text-3)">No open work items match.</div>`;
}

function todayHTML() {
  const plan = composeToday(todayDay());
  const off = view.todayOffset || 0;
  const title = off === 0 ? 'Today' : off === 1 ? 'Tomorrow' : off === -1 ? 'Yesterday' : parseDay(plan.day).toLocaleDateString(undefined, { weekday: 'long' });
  const date = parseDay(plan.day).toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric' });
  const n = plan.planned.length;
  const block = (heading, icon, tasks) => tasks.length ? `<div class="block"><h3>${ic(icon, 's13')}${heading}<span class="n">${tasks.length}</span></h3><div class="box">${tasks.map((t) => todayRow(t, false)).join('')}</div></div>` : '';
  return `<div class="content" data-scroll="today"><div class="home today">
    <div class="today-head"><div><h2>${title}</h2><p class="sub">${date} · ${n ? `${plan.done} of ${n} done` : 'Nothing planned yet'}</p></div><span class="grow"></span><div class="today-nav">
      <button class="btn bare round" data-act="today-shift" data-v="-1" title="Day before">${ic('chevron-left')}</button>
      <button class="btn small" data-act="today-shift" data-v="0" ${off === 0 ? 'disabled' : ''}>Today</button>
      <button class="btn bare round" data-act="today-shift" data-v="1" title="Next day">${ic('chevron-right')}</button>
      <button class="btn small" data-act="open-review">${ic('history', 's13')}Weekly review</button></div></div>
    <div class="block"><h3>${ic('sun', 's13')}Planned<span class="n">${n ? `${plan.done} of ${n} done` : ''}</span></h3>
      <div class="box">
        ${n ? `<div class="progress today-progress"><i style="width:${(100 * plan.done) / n}%"></i></div>` : ''}
        ${plan.planned.map((t) => todayRow(t, true)).join('') || `<div class="trow" style="color:var(--text-3)">Pick what you'll work on: add items below, or search.</div>`}
        <input class="today-add" data-input="today-add" data-keep="today-add" placeholder="Add a work item to the day… (type to search)" value="${esc(view.todayQuery || '')}">
        <div id="today-results">${todayResults()}</div>
        ${plan.planned.length > plan.done ? `<div class="today-foot"><button class="btn small" data-act="today-move-open">${ic('arrow-right', 's13')}Move what's open to the next day</button></div>` : ''}
      </div></div>
    ${block('Overdue', 'circle-alert', plan.overdue)}
    ${block(off === 0 ? 'Due today' : 'Due this day', 'calendar', plan.due)}
    ${block(`Still open from ${plan.carriedFrom ? shortDay(plan.carriedFrom) : ''}`, 'history', plan.carried)}
  </div></div>`;
}

function setPlanLocally(day, ids) {
  D.today = (D.today || []).filter((e) => e.day !== day).concat(ids.map((task_id, i) => ({ day, task_id, sort_order: i })));
}
function plan(id, day = todayDay()) {
  rememberPlans('plan change', [day]);
  const ids = planIds(day);
  if (!ids.includes(id)) setPlanLocally(day, [...ids, id]);
  view.todayQuery = '';
  render();
  send('plan_task', { day, task_id: id });
}
function unplan(id, day = todayDay()) {
  rememberPlans('plan change', [day]);
  setPlanLocally(day, planIds(day).filter((x) => x !== id));
  render();
  send('unplan_task', { day, task_id: id });
}
function planTomorrow(id) {
  const day = todayDay(), next = dayAdd(day, 1);
  rememberPlans('move to tomorrow', [day, next]);
  setPlanLocally(day, planIds(day).filter((x) => x !== id));
  if (!planIds(next).includes(id)) setPlanLocally(next, [...planIds(next), id]);
  render();
  send('plan_task', { day: next, task_id: id }).then(() => send('unplan_task', { day, task_id: id }));
  toast('Moved to the next day');
}
async function moveOpenToTomorrow() {
  const day = todayDay(), next = dayAdd(day, 1);
  rememberPlans('move to tomorrow', [day, next]);
  const result = await api('move_open_plan', { from: day, to: next }).catch(() => null);
  if (result) toast(result.moved === 1 ? 'Moved 1 open item to the next day' : `Moved ${result.moved} open items to the next day`);
  load();
}
function toggleToday(id) {
  if (!id) return;
  const day = today();
  if (planIds(day).includes(id)) { unplan(id, day); toast('Taken off today’s plan'); } else { plan(id, day); toast('Added to today’s plan'); }
}

/* ---------- Weekly review ---------- */

async function openReview(offset = 0) {
  const day = dayAdd(today(), offset * 7);
  const review = await api('weekly_review', { day, utc_offset_minutes: -new Date().getTimezoneOffset() }).catch(() => null);
  if (!review) return;
  openOverlay('review', { offset, review });
}
function reviewHTML() {
  const r = overlay.review;
  const span = `${parseDay(r.week_start).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })} – ${parseDay(r.week_end).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })}`;
  return `<div class="sheet wide" role="dialog" aria-label="Weekly review">
    <div class="sheet-head">${ic('history')}<h2>Weekly review</h2><span class="grow"></span><button class="btn bare round" data-act="close-overlay">${ic('x')}</button></div>
    <div class="sheet-body"><div class="review-sum"><b>${span}</b> · ${esc(r.summary)}</div><div class="md review-md">${markdown(r.markdown.replace(/^# .*\n+/, '').replace(`${r.summary}\n`, ''))}</div></div>
    <div class="sheet-foot"><button class="btn bare round" data-act="review-shift" data-v="-1" title="Week before">${ic('chevron-left')}</button>
      <button class="btn bare round" data-act="review-shift" data-v="1" title="Next week" ${overlay.offset >= 0 ? 'disabled' : ''}>${ic('chevron-right')}</button>
      <span class="grow"></span><button class="btn" data-act="review-copy">${ic('copy', 's13')}Copy</button><button class="btn primary" data-act="close-overlay">Done</button></div>
  </div>`;
}

/* ---------- Reminder settings ---------- */

let reminders = null;
async function loadReminders() {
  reminders = await api('reminder_settings').catch(() => null);
  if (overlay?.kind === 'settings') renderOverlay();
}
const randomTopic = () => 'openboard-' + Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => 'abcdefghijkmnpqrstuvwxyz23456789'[b & 31]).join('');
async function saveReminders(change) {
  if (!reminders) return;
  const next = { ...reminders, ...change, time_zone: Intl.DateTimeFormat().resolvedOptions().timeZone || '', app_url: location.origin };
  if (next.phone && !next.ntfy_topic.trim()) next.ntfy_topic = randomTopic();
  if (!next.ntfy_server.trim()) next.ntfy_server = 'https://ntfy.sh';
  const saved = await api('save_reminder_settings', { settings: next }).catch(() => null);
  if (saved) reminders = saved;
  renderOverlay();
}
function remindersHTML() {
  if (!reminders) return `<div class="settings-title">Reminders</div><div class="settings-group"><div class="formline"><span class="k" style="color:var(--text-3)">Loading…</span></div></div>`;
  const r = reminders;
  const time = (key, label, hint = '') => `<div class="formline"><span class="k">${label}${hint ? `<small>${hint}</small>` : ''}</span><input type="time" value="${esc(r[key])}" data-change="rem-time" data-k="${key}"></div>`;
  const toggle = (key, label, hint = '') => `<div class="formline"><span class="k">${label}${hint ? `<small>${hint}</small>` : ''}</span><input type="checkbox" class="switch" ${r[key] ? 'checked' : ''} data-change="rem-toggle" data-k="${key}"></div>`;
  const days = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
  return `<div class="settings-title">Reminders</div>
    <div class="settings-group">
      <div class="formline"><span class="k" style="color:var(--text-2);font-size:12px">Plan your day on the Today page. Reminders ask about it: what's due in the morning, a check-in at midday, what's left two hours before the end of the day, and a wrap-up, plus a weekly review. Times are in ${esc(Intl.DateTimeFormat().resolvedOptions().timeZone || 'your time zone')}; clear one to turn it off.</span></div>
      ${toggle('enabled', 'Reminders')}
      ${time('morning', 'Plan your day')}${time('midday', 'Midday check-in')}${time('afternoon', 'Two hours left')}${time('end_of_day', 'Wrap up the day')}
      <div class="formline"><span class="k">Weekly review</span><select data-change="rem-day">${days.map((d, i) => `<option value="${i + 1}" ${r.review_weekday === i + 1 ? 'selected' : ''}>${d}</option>`).join('')}</select><input type="time" value="${esc(r.review_time)}" data-change="rem-time" data-k="review_time"></div>
      <div class="formline"><span class="k">Weekends too<small>Off: the day's reminders come Monday to Friday.</small></span><input type="checkbox" class="switch" ${r.workdays.includes(6) && r.workdays.includes(7) ? 'checked' : ''} data-change="rem-weekends"></div>
      ${toggle('desktop', 'Desktop app notifications', 'From the OpenBoard desktop app while it is open.')}
      ${toggle('phone', 'Phone notifications (ntfy)', 'This server sends them, so they come even when your computer is off.')}
      ${r.phone ? `
      <div class="formline"><span class="k" style="color:var(--text-3);font-size:11.5px">Install the free ntfy app (App Store, Google Play, or F-Droid), tap +, and subscribe to the topic below on the same server. Anyone who knows a topic on ntfy.sh can read it, so keep the long random name, or use your own ntfy server with a token.</span></div>
      <div class="formline"><span class="k">ntfy server</span><input class="field" value="${esc(r.ntfy_server)}" data-change="rem-text" data-k="ntfy_server" placeholder="https://ntfy.sh"></div>
      <div class="formline"><span class="k">Topic</span><input class="field" value="${esc(r.ntfy_topic)}" data-change="rem-text" data-k="ntfy_topic"><button class="btn small" data-act="rem-new-topic" title="A new random topic">${ic('sparkles', 's13')}New</button></div>
      <div class="formline"><span class="k">Access token<small>Only for a protected topic on your own ntfy server.</small></span><input class="field" type="password" autocomplete="off" data-change="rem-token" placeholder="${r.ntfy_token_set ? 'Saved (empty keeps it)' : 'None'}"></div>
      <div class="formline"><span class="k"></span><button class="btn small" data-act="rem-test">Send a test</button></div>` : ''}
    </div>`;
}
function reminderChange(el) {
  switch (el.dataset.change) {
    case 'rem-time': saveReminders({ [el.dataset.k]: el.value }); return true;
    case 'rem-toggle': saveReminders({ [el.dataset.k]: el.checked }); return true;
    case 'rem-day': saveReminders({ review_weekday: Number(el.value) }); return true;
    case 'rem-weekends': saveReminders({ workdays: el.checked ? [1, 2, 3, 4, 5, 6, 7] : [1, 2, 3, 4, 5] }); return true;
    case 'rem-text': saveReminders({ [el.dataset.k]: el.value.trim() }); return true;
    case 'rem-token': if (el.value.trim()) saveReminders({ ntfy_token: el.value.trim() }); return true;
  }
  return false;
}

/* ================= Undo ================= */

// Before a change the page keeps a copy of each work item it touches (and of a day's plan); undo
// puts them back through the same calls, and keeps what it replaced for redo. A new work item's
// "before" is "not there": undoing it archives it. Deleting asks first and isn't undone.
const undoStack = [], redoStack = [];
let lastUndoKey = null, lastUndoAt = 0;
function snapTask(id) {
  const t = I.task.get(id);
  if (!t) return { id, task: null, index: 0 };
  const lane = (I.byLane.get(t.lane_id) || []).slice().sort(byOrder);
  return { id, task: structuredClone(t), index: Math.max(0, lane.indexOf(t)) };
}
function pushUndo(step, key = null) {
  const now = Date.now();
  if (key && key === lastUndoKey && now - lastUndoAt < 60000 && undoStack.length) { lastUndoAt = now; redoStack.length = 0; return; }
  lastUndoKey = key; lastUndoAt = now;
  undoStack.push(step);
  if (undoStack.length > 50) undoStack.shift();
  redoStack.length = 0;
}
function remember(label, ids, key = null) { pushUndo({ label, tasks: ids.map(snapTask), plans: [] }, key); }
function rememberPlans(label, days) { pushUndo({ label, tasks: [], plans: days.map((day) => ({ day, ids: planIds(day) })) }); }
// What `step` would change, as it is now (an item missing from the state is archived).
function captureLike(step) {
  return {
    label: step.label,
    tasks: step.tasks.map((s) => (I.task.has(s.id) ? snapTask(s.id) : { ...s, archived: !!s.task || s.archived })),
    plans: step.plans.map(({ day }) => ({ day, ids: planIds(day) })),
  };
}
async function restoreStep(step) {
  for (const s of step.tasks) {
    const current = I.task.get(s.id);
    if (!s.task || s.archived) { if (current) await api('archive_task', { id: s.id }); continue; }
    if (!current) await api('restore_task', { id: s.id });
    const want = s.task;
    const fields = {};
    for (const k of ['title', 'notes', 'kind', 'priority', 'due_date', 'module_id', 'estimate_minutes']) if (!current || JSON.stringify(current[k]) !== JSON.stringify(want[k])) fields[k] = want[k];
    if (!current || [...current.label_ids].sort().join() !== [...want.label_ids].sort().join()) fields.label_ids = want.label_ids;
    if (Object.keys(fields).length) await api('update_task', { id: s.id, ...fields });
    const now = current && snapTask(s.id);
    if (!now || now.task.lane_id !== want.lane_id || now.index !== s.index) await api('move_task', { id: s.id, lane_id: want.lane_id, index: s.index });
    histories.delete(s.id);
  }
  for (const p of step.plans) await api('set_day_plan', { day: p.day, task_ids: p.ids });
}
let undoing = false;
async function undo(redo = false) {
  if (undoing) return;
  const from = redo ? redoStack : undoStack, to = redo ? undoStack : redoStack;
  const step = from.pop();
  if (!step) return toast(redo ? 'Nothing to redo' : 'Nothing to undo');
  undoing = true;
  lastUndoKey = null;
  const inverse = captureLike(step);
  try {
    await restoreStep(step);
    to.push(inverse);
    toast(`${redo ? 'Redid' : 'Undid'} ${step.label}`);
  } catch {
    // The error showed as a toast.
  } finally {
    undoing = false;
    load();
  }
}

/* ---------- Keyboard ---------- */

// Every action with a shortcut, and its keys. Settings › Keyboard shortcuts changes them; the changed
// ones are kept in settings.shortcuts. A binding reads "Mod+Shift+Z" (Mod is ⌘ on a Mac, else Ctrl).
const SHORTCUTS = [
  ['search', 'Search and commands', 'General', ['Mod+K', '/']],
  ['new-task', 'New work item', 'General', ['N', 'C']],
  ['undo', 'Undo', 'General', ['Mod+Z']],
  ['redo', 'Redo', 'General', ['Mod+Y', 'Mod+Shift+Z']],
  ['settings', 'Settings', 'General', ['Mod+,']],
  ['home', 'Home', 'Go to', ['Alt+0']],
  ['today', 'Today', 'Go to', ['T']],
  ['calendar', 'Calendar', 'Go to', ['L']],
  ['next-project', 'Next project', 'Go to', ['Alt+Right']],
  ['previous-project', 'Previous project', 'Go to', ['Alt+Left']],
  ['timer', 'Start or stop the timer', 'Work item', ['.']],
  ['plan-today', 'Add to today, or take off', 'Work item', ['D']],
  ['done', 'Mark done', 'Work item', ['Mod+Enter']],
  ['next-lane', 'Move to the next lane', 'Work item', [']']],
  ['previous-lane', 'Move to the previous lane', 'Work item', ['[']],
  ['add-to-calendar', 'Add to calendar (.ics)', 'Work item', ['Shift+C']],
  ['sidebar', 'Show or hide the sidebar', 'View', ['Mod+\\']],
].map(([id, label, group, keys]) => ({ id, label, group, keys }));
const FIXED_SHORTCUTS = [['Go to project 1 to 9', 'Alt+1 … 9'], ['Close or cancel', 'Escape']];
const shortcutKeys = (id) => settings.shortcuts?.[id] ?? SHORTCUTS.find((s) => s.id === id)?.keys ?? [];
const KEY_NAMES = { ArrowRight: 'Right', ArrowLeft: 'Left', ArrowUp: 'Up', ArrowDown: 'Down', ' ': 'Space' };
// The binding of a key press, or null for a modifier on its own.
function bindingOf(e) {
  if (['Shift', 'Control', 'Alt', 'Meta', 'AltGraph', 'CapsLock', 'Dead', 'Unidentified'].includes(e.key)) return null;
  // Letters and digits by their place, so Alt (which types other characters on a Mac) still reads them.
  const key = /^Key[A-Z]$/.test(e.code) ? e.code.slice(3) : /^Digit\d$/.test(e.code) ? e.code.slice(5)
    : KEY_NAMES[e.key] || (e.key.length === 1 ? e.key.toUpperCase() : e.key);
  // Shift changes punctuation itself (Shift / is ?), so it counts for letters and named keys only.
  const shift = e.shiftKey && (/^[A-Z]$/.test(key) || key.length > 1);
  return [(e.metaKey || e.ctrlKey) && 'Mod', e.altKey && 'Alt', shift && 'Shift', key].filter(Boolean).join('+');
}
function shortcutFor(e) {
  const b = bindingOf(e);
  return b && SHORTCUTS.find((s) => shortcutKeys(s.id).includes(b))?.id;
}
// How a binding reads: ⌘⇧Z on a Mac, Ctrl Shift Z elsewhere.
function showKeys(binding) {
  const parts = binding.endsWith('++') ? [...binding.slice(0, -2).split('+'), '+'] : binding.split('+');
  const names = mac ? { Mod: '⌘', Alt: '⌥', Shift: '⇧', Enter: '↩' } : { Mod: 'Ctrl' };
  return parts.map((p) => names[p] || p).join(mac ? '' : ' ');
}
const keysText = (id) => shortcutKeys(id).map(showKeys).join(' or ');
function setShortcut(id, keys) {
  const map = { ...(settings.shortcuts || {}) };
  const defaults = SHORTCUTS.find((s) => s.id === id).keys;
  if (keys.join('\n') === defaults.join('\n')) delete map[id]; else map[id] = keys;
  settings.shortcuts = map;
}
// Gives an action new keys; another action that had them gives them up.
function recordShortcut(id, binding) {
  if (/^Alt\+[1-9]$/.test(binding)) return toast(`${showKeys(binding)} goes to a project and can't be changed.`, true);
  if (['Tab', 'Enter', 'Shift+Tab'].includes(binding)) return toast(`${showKeys(binding)} on its own can't be a shortcut.`, true);
  let moved = '';
  for (const other of SHORTCUTS) {
    if (other.id === id) continue;
    const keys = shortcutKeys(other.id);
    if (keys.includes(binding)) { setShortcut(other.id, keys.filter((k) => k !== binding)); moved = other.label; }
  }
  setShortcut(id, [binding]);
  view.recording = null; saveSettings(); render();
  if (moved) toast(`${showKeys(binding)} moved from ${moved} to ${SHORTCUTS.find((s) => s.id === id).label}.`);
}
function resetShortcut(id) {
  setShortcut(id, SHORTCUTS.find((s) => s.id === id).keys);
  for (const b of shortcutKeys(id)) for (const other of SHORTCUTS) {
    if (other.id !== id && shortcutKeys(other.id).includes(b)) setShortcut(other.id, shortcutKeys(other.id).filter((k) => k !== b));
  }
  saveSettings(); render();
}
function shortcutsHTML() {
  let group = '';
  const rows = SHORTCUTS.map((s) => {
    const head = s.group !== group ? `<div class="sc-group">${esc((group = s.group))}</div>` : '';
    const changed = settings.shortcuts && s.id in settings.shortcuts;
    const rec = view.recording === s.id;
    return `${head}<div class="formline sc-row"><span class="k">${esc(s.label)}</span>
      ${changed ? `<button class="btn bare round small" data-act="sc-reset" data-id="${s.id}" title="Back to the default">${ic('undo-2', 's13')}</button>` : ''}
      <button class="btn small sc-keys ${rec ? 'on-tint' : ''}" data-act="sc-record" data-id="${s.id}">${rec ? 'Press keys…' : esc(keysText(s.id)) || 'None'}</button></div>`;
  }).join('');
  const fixed = FIXED_SHORTCUTS.map(([label, keys]) => `<div class="formline sc-row"><span class="k">${label}</span><span class="sc-fixed">${esc(keys.split(' ').map((k) => (k.includes('+') ? showKeys(k) : k)).join(' '))}</span></div>`).join('');
  // On a phone they matter only with a keyboard connected, so the list waits behind a button.
  if (phone() && !view.showShortcuts) {
    return `<div class="settings-title">Keyboard shortcuts</div>
      <div class="settings-group"><div class="formline"><span class="k sc-hint">For a keyboard connected to this device.</span>
        <button class="btn small" data-act="sc-show">${ic('command', 's13')}Show</button></div></div>`;
  }
  return `<div class="settings-title">Keyboard shortcuts</div>
    <div class="settings-group">
      <div class="formline"><span class="k sc-hint">${view.recording ? 'Press the new keys. Escape cancels, Backspace leaves the action without a shortcut.' : `${phone() ? 'Tap' : 'Click'} a shortcut, then press the new keys. Keys another action used move to the new one.`}</span>
        <button class="btn small" data-act="sc-reset-all">${ic('undo-2', 's13')}Restore defaults</button></div>
      ${rows}<div class="sc-group">Fixed</div>${fixed}
    </div>`;
}
Object.assign(A, {
  'sc-record': (el) => { view.recording = view.recording === el.dataset.id ? null : el.dataset.id; render(); },
  'sc-reset': (el) => resetShortcut(el.dataset.id),
  'sc-show': () => { view.showShortcuts = true; render(); },
  'sc-reset-all': () => { settings.shortcuts = {}; view.recording = null; saveSettings(); render(); toast('All shortcuts are back to their defaults.'); },
});

document.addEventListener('keydown', (e) => {
  // A shortcut being changed in Settings takes the next key press.
  if (view.recording && overlay?.kind === 'settings') {
    const b = bindingOf(e);
    if (!b) return;
    e.preventDefault(); e.stopPropagation();
    if (b === 'Escape') { view.recording = null; return render(); }
    if (b === 'Backspace' || b === 'Delete') { setShortcut(view.recording, []); view.recording = null; saveSettings(); return render(); }
    return recordShortcut(view.recording, b);
  }
  view.recording = null;
}, true);

document.addEventListener('keydown', (e) => {
  const mod = e.metaKey || e.ctrlKey;
  const t = e.target;
  const inField = typing(t);
  const act = shortcutFor(e);
  // Shortcuts with ⌘/Ctrl work in fields too; search also closes the search it opened.
  if (act === 'search' && mod) { e.preventDefault(); overlay?.kind === 'search' ? closeOverlay() : A.search(); return; }
  if (e.key === 'Escape') {
    if (t.dataset?.input === 'today-add' && t.value) { view.todayQuery = ''; t.value = ''; patch($('#today-results'), ''); return; }
    if ($('#menu').innerHTML) return closeMenu();
    if (overlay) return closeOverlay();
    if (inField) return t.blur();
    if (view.drawer) { view.drawer = false; return render(); }
    if (view.task) return closePanel();
    return;
  }
  if (overlay?.kind === 'search' && ['ArrowDown', 'ArrowUp', 'Enter'].includes(e.key)) {
    e.preventDefault();
    const n = overlay.items.length;
    if (e.key === 'Enter') { const it = overlay.items[overlay.hl || 0]; closeOverlayQuiet(); it?.run(); render(); return; }
    overlay.hl = ((overlay.hl || 0) + (e.key === 'ArrowDown' ? 1 : -1) + n) % n;
    renderSearchResults();
    $('#overlay .mi.hl')?.scrollIntoView({ block: 'nearest' });
    return;
  }
  if (overlay?.kind === 'new-task' && e.key === 'Enter' && (mod || t.dataset.input === 'draft-title')) { e.preventDefault(); return createTask(); }
  if (overlay?.kind === 'ask' && e.key === 'Enter' && !(overlay.multiline && !mod)) { e.preventDefault(); return askOK(); }
  if (overlay?.kind === 'project' && e.key === 'Enter' && t.tagName === 'INPUT') { e.preventDefault(); return saveProject(); }
  if (t.dataset?.input === 'title' && e.key === 'Enter') { e.preventDefault(); t.blur(); return; }
  if (t.dataset?.change === 'estimate' && e.key === 'Enter') { e.preventDefault(); t.blur(); return; }
  if (['log-length', 'log-day', 'log-note'].includes(t.id) && e.key === 'Enter') { e.preventDefault(); return logTime(); }
  if (t.dataset?.input === 'today-add' && e.key === 'Enter') { e.preventDefault(); const id = $('#today-results [data-act="today-plan"]')?.dataset.id; if (id) plan(id); return; }
  if (t.dataset?.input === 'today-add' && e.key === 'Escape') { view.todayQuery = ''; t.value = ''; patch($('#today-results'), ''); return; }
  if ((act === 'undo' || act === 'redo') && mod) { if (inField || overlay) return; e.preventDefault(); return undo(act === 'redo'); }
  if (act === 'done' && mod) { if (view.task) { e.preventDefault(); markDone(view.task); } return; }
  if (act === 'sidebar' && mod) { e.preventDefault(); return A['toggle-sidebar'](); }
  if (act === 'settings' && mod) { e.preventDefault(); return openOverlay('settings'); }
  if (inField || overlay) return;
  if (!act && e.altKey && !mod && /^Digit[1-9]$/.test(e.code)) {
    e.preventDefault();
    const p = I.active[Number(e.code.slice(5)) - 1];
    if (p) openSpace(p.id);
    return;
  }
  if (!act) return;
  e.preventDefault();
  const step = (d) => { const i = I.active.findIndex((p) => p.id === view.project) + d; if (I.active[i]) openSpace(I.active[i].id); };
  const run = {
    search: () => A.search(), 'new-task': () => newTask(), undo: () => undo(false), redo: () => undo(true),
    settings: () => openOverlay('settings'), home: () => go('home'), today: () => { view.todayOffset = 0; go('today'); },
    calendar: () => go('calendar-all'), 'next-project': () => step(1), 'previous-project': () => step(-1),
    timer: () => { if (view.task && !isTiming(view.task)) return startTimer(view.task); if (I.running) return stopTimer(); },
    'plan-today': () => view.task && toggleToday(view.task), done: () => view.task && markDone(view.task),
    'add-to-calendar': () => view.task && openEvent(view.task),
    'next-lane': () => moveSelected(1), 'previous-lane': () => moveSelected(-1), sidebar: () => A['toggle-sidebar'](),
  }[act];
  return run?.();
});

/* ================= Dragging cards ================= */

// A plain pointer drag, so it works the same with a mouse and on a phone: with a mouse it starts when
// the card moves a few pixels, on a touch screen after holding the card for a moment (a quick swipe
// still scrolls). The lane under the finger opens a gap where the card will land.
let press = null, drag = null;

document.addEventListener('pointerdown', (e) => {
  const card = e.target.closest('.card[data-task], .cal-item[data-task]');
  if (!card || e.button > 0 || e.target.closest('button, input, textarea, a')) return;
  press = { card, id: card.dataset.task, x: e.clientX, y: e.clientY, touch: e.pointerType !== 'mouse', timer: 0 };
  if (press.touch) {
    const p = press;
    p.timer = setTimeout(() => { if (press === p) startDrag(p.x, p.y); }, 350);
  }
});
document.addEventListener('pointermove', (e) => {
  if (drag) { e.preventDefault(); moveDrag(e.clientX, e.clientY); return; }
  if (!press) return;
  const dist = Math.hypot(e.clientX - press.x, e.clientY - press.y);
  if (press.touch) { if (dist > 10) { clearTimeout(press.timer); press = null; } else { press.x = e.clientX; press.y = e.clientY; } }
  else if (dist > 5) startDrag(e.clientX, e.clientY);
}, { passive: false });
document.addEventListener('pointerup', (e) => {
  if (press) clearTimeout(press.timer);
  press = null;
  if (drag) endDrag(e.clientX, e.clientY);
});
document.addEventListener('pointercancel', () => { if (press) clearTimeout(press.timer); press = null; if (drag) cancelDrag(); });
// While dragging on a phone, the page must not scroll under the finger.
document.addEventListener('touchmove', (e) => { if (drag) e.preventDefault(); }, { passive: false });
document.addEventListener('contextmenu', (e) => { if (e.target.closest('.card, .cal-item') && (drag || press?.touch)) e.preventDefault(); });

function startDrag(x, y) {
  const { card, id } = press;
  const rect = card.getBoundingClientRect();
  if (card.classList.contains('cal-item')) {
    // On the calendar a card goes to a day, or to the TBD and no-date lists.
    const ghost = card.cloneNode(true);
    ghost.classList.add('drag-ghost', 'cal-ghost');
    Object.assign(ghost.style, { width: rect.width + 'px', left: rect.left + 'px', top: rect.top + 'px' });
    document.body.append(ghost);
    card.classList.add('dragging');
    document.body.classList.add('dragging');
    navigator.vibrate?.(8);
    drag = { cal: true, id, card, ghost, dx: x - rect.left, dy: y - rect.top, x, y, target: null, raf: 0 };
    press = null;
    window.getSelection()?.removeAllRanges();
    return;
  }
  const ghost = card.cloneNode(true);
  ghost.classList.add('drag-ghost');
  ghost.style.width = rect.width + 'px';
  ghost.style.left = rect.left + 'px';
  ghost.style.top = rect.top + 'px';
  document.body.append(ghost);
  const gap = document.createElement('div');
  gap.className = 'drop-gap show';
  gap.style.setProperty('--gap-h', rect.height + 'px');
  card.after(gap);
  card.classList.add('dragging');
  document.body.classList.add('dragging');
  $('.board')?.classList.add('free');
  navigator.vibrate?.(8);
  drag = { id, card, ghost, gap, dx: x - rect.left, dy: y - rect.top, x, y, lane: card.closest('.lane'), raf: 0 };
  press = null;
  window.getSelection()?.removeAllRanges();
  drag.raf = requestAnimationFrame(autoScroll);
}

function moveDrag(x, y) {
  drag.x = x; drag.y = y;
  drag.ghost.style.left = x - drag.dx + 'px';
  drag.ghost.style.top = y - drag.dy + 'px';
  if (drag.cal) {
    const target = document.elementFromPoint(x, y)?.closest('[data-drop-day]') || null;
    if (target !== drag.target) { drag.target?.classList.remove('drop-target'); target?.classList.add('drop-target'); drag.target = target; }
    return;
  }
  let lane = document.elementFromPoint(x, y)?.closest('.lane');
  const tab = !lane && document.elementFromPoint(x, y)?.closest('.lane-tabs button');
  if (tab) lane = $$('.lane')[Number(tab.dataset.i)];
  if (!lane) return;
  if (lane !== drag.lane) { drag.lane?.classList.remove('drop-target'); drag.lane = lane; }
  lane.classList.add('drop-target');
  const list = $('.cards', lane);
  const cards = $$('.card:not(.dragging)', list);
  const before = tab ? cards[0] : cards.find((c) => { const r = c.getBoundingClientRect(); return y < r.top + r.height / 2; });
  if (before) { if (drag.gap.nextElementSibling !== before) list.insertBefore(drag.gap, before); }
  else if (drag.gap.parentElement !== list || drag.gap.nextElementSibling) list.append(drag.gap);
}

function autoScroll() {
  if (!drag) return;
  const board = $('.board');
  const edge = phone() ? 36 : 60;
  if (board) {
    const r = board.getBoundingClientRect();
    const speed = drag.x < r.left + edge ? -1 : drag.x > r.right - edge ? 1 : 0;
    if (speed) { board.scrollLeft += speed * (phone() ? 9 : 12); moveDrag(drag.x, drag.y); }
  }
  const list = drag.lane && $('.cards', drag.lane);
  if (list) {
    const r = list.getBoundingClientRect();
    const speed = drag.y < r.top + 40 ? -1 : drag.y > r.bottom - 40 ? 1 : 0;
    if (speed) list.scrollTop += speed * 10;
  }
  drag.raf = requestAnimationFrame(autoScroll);
}

function finishDrag() {
  cancelAnimationFrame(drag.raf);
  drag.ghost.remove();
  drag.gap?.remove();
  drag.target?.classList.remove('drop-target');
  drag.card.classList.remove('dragging');
  drag.lane?.classList.remove('drop-target');
  document.body.classList.remove('dragging');
  const board = $('.board');
  board?.classList.remove('free');
  drag = null;
  if (renderLater) { renderLater = false; render(); }
}

function endDrag() {
  if (drag.cal) {
    const { id, target } = drag;
    finishDrag();
    suppressClick = true;
    setTimeout(() => { suppressClick = false; }, 0);
    if (target) setDueFromCalendar(id, target.dataset.dropDay); else render();
    return;
  }
  const { id, gap, lane } = drag;
  const laneId = gap.closest('.lane')?.dataset.lane || lane?.dataset.lane;
  // Where the gap sits among the visible cards, turned into a place in the whole lane (filters can hide some).
  const next = gap.nextElementSibling?.closest?.('.card:not(.dragging)');
  finishDrag();
  suppressClick = true;
  setTimeout(() => { suppressClick = false; }, 0);
  if (!laneId) return render();
  const full = (I.byLane.get(laneId) || []).filter((t) => t.id !== id);
  let index = full.length;
  if (next) index = full.findIndex((t) => t.id === next.dataset.task);
  else {
    const visible = filtered(full);
    if (visible.length && filtering()) index = full.indexOf(visible[visible.length - 1]) + 1;
  }
  const t = I.task.get(id);
  const now = (I.byLane.get(t.lane_id) || []).filter((x) => x.id !== id);
  if (t.lane_id === laneId && now.indexOf(I.task.get(next?.dataset.task)) === index && (I.byLane.get(laneId) || []).indexOf(t) === index) return render();
  moveTask(id, laneId, Math.max(0, index));
}
function cancelDrag() { finishDrag(); render(); }

/* ---------- Phone lane tabs follow the board ---------- */

const bound = new WeakSet();
function syncLaneTabs() {
  const board = $('.board');
  if (!board || bound.has(board)) { markLaneTab(); return; }
  bound.add(board);
  board.addEventListener('scroll', markLaneTab, { passive: true });
  markLaneTab();
}
function markLaneTab() {
  const board = $('.board');
  if (!board) return;
  const lanes = $$('.lane', board);
  const middle = board.scrollLeft + board.clientWidth / 2;
  let best = 0;
  lanes.forEach((l, i) => { if (Math.abs(l.offsetLeft + l.offsetWidth / 2 - middle) < Math.abs(lanes[best].offsetLeft + lanes[best].offsetWidth / 2 - middle)) best = i; });
  $$('.lane-tabs button').forEach((b, i) => {
    const on = i === best;
    if (b.classList.contains('on') !== on) { b.classList.toggle('on', on); if (on) b.scrollIntoView({ inline: 'nearest', block: 'nearest' }); }
  });
}

/* ---------- Swipe from the left edge opens the sidebar on a phone ---------- */

let edge = null;
document.addEventListener('touchstart', (e) => {
  const touch = e.touches[0];
  if (phone() && !view.drawer && !view.task && !overlay && touch.clientX < 22) edge = { x: touch.clientX, y: touch.clientY };
  else if (phone() && view.drawer) edge = { x: touch.clientX, y: touch.clientY, closing: true };
}, { passive: true });
document.addEventListener('touchend', (e) => {
  if (!edge) return;
  const touch = e.changedTouches[0];
  const dx = touch.clientX - edge.x, dy = Math.abs(touch.clientY - edge.y);
  if (!edge.closing && dx > 60 && dy < 50) { view.drawer = true; render(); }
  if (edge.closing && dx < -60 && dy < 50) { view.drawer = false; render(); }
  edge = null;
}, { passive: true });

/* ================= Toast, sign in, start ================= */

let toastTimer = 0;
function toast(text, error = false) {
  const el = $('#toast');
  el.textContent = text;
  el.className = `show ${error ? 'error' : ''}`;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.className = ''; }, error ? 3500 : 2000);
}

let session = {};
const postJSON = (url, body) => fetch(url, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

// The sign-in screen: create the login (first visit, or a forgotten password, with the access token),
// sign in with name and password (and a code when two-step sign-in is on), or, before there is a
// login, the access token alone.
function showLogin(mode) {
  mode ||= session.setup_needed ? 'setup' : session.has_login ? 'login' : 'token';
  $('.login')?.remove();
  events?.close();
  const box = document.createElement('div');
  box.className = 'login';
  const field = (name, placeholder, type = 'text', auto = '', extra = '') => `<input class="field" type="${type}" name="${name}" placeholder="${placeholder}" autocomplete="${auto}" autocapitalize="off" spellcheck="false" ${extra}>`;
  const bodies = {
    login: `<p>Sign in to your OpenBoard.</p>
      ${field('name', 'User name', 'text', 'username', 'required autofocus')}
      ${field('password', 'Password', 'password', 'current-password', 'required')}
      <div class="code" hidden>${field('code', '6-digit code', 'text', 'one-time-code', 'inputmode="numeric" maxlength="6"')}</div>
      <button class="btn primary" style="height:34px">Sign in</button>
      <button type="button" class="linkish" data-mode="reset">Forgot your password?</button>`,
    setup: `<p>${mode === 'reset' ? '' : 'Welcome. '}Choose a user name and a password${mode === 'reset' ? '' : ' for signing in'} (10 characters or more). Prove it’s your server with the access token you set on it (OPENBOARD_TOKEN).</p>
      ${field('token', 'Access token', 'password', 'off', 'required autofocus')}
      ${field('name', 'User name', 'text', 'username', 'required')}
      ${field('password', 'New password', 'password', 'new-password', 'required minlength="10"')}
      ${field('again', 'New password again', 'password', 'new-password', 'required')}
      <button class="btn primary" style="height:34px">${mode === 'reset' ? 'Save and sign in' : 'Create login'}</button>
      ${mode === 'reset' ? '<p class="hint">Not the admin? Ask them for a new link: it lets you choose a new password.</p><button type="button" class="linkish" data-mode="login">Back to sign in</button>' : ''}`,
    token: `<p>Enter the access token set on your server (OPENBOARD_TOKEN).</p>
      ${field('token', 'Access token', 'password', 'current-password', 'required autofocus')}
      <button class="btn primary" style="height:34px">Sign in</button>`,
  };
  box.innerHTML = `<form><img src="/icon.svg" alt=""><h1>OpenBoard</h1>${bodies[mode === 'reset' ? 'setup' : mode]}<p class="err" role="alert" style="color:var(--red);min-height:16px"></p></form>`;
  document.body.append(box);
  document.getElementById('app').classList.remove('loading');
  applyTheme(null);
  const form = box.querySelector('form');
  const err = box.querySelector('.err');
  form.querySelectorAll('[data-mode]').forEach((b) => { b.onclick = () => showLogin(b.dataset.mode); });
  form.onsubmit = async (e) => {
    e.preventDefault();
    const v = Object.fromEntries(new FormData(form));
    if ((mode === 'setup' || mode === 'reset') && v.password !== v.again) { err.textContent = 'The two passwords don’t match.'; return; }
    const button = form.querySelector('.btn.primary');
    button.disabled = true;
    err.textContent = '';
    const url = mode === 'setup' || mode === 'reset' ? '/api/setup' : '/api/login';
    const response = await postJSON(url, v).catch(() => null);
    button.disabled = false;
    if (response?.ok) { box.remove(); start(); return; }
    const body = await response?.json().catch(() => ({})) || { error: 'The server can’t be reached.' };
    if (body.need_code) {
      const code = box.querySelector('.code');
      if (code.hidden) { code.hidden = false; code.querySelector('input').focus(); err.textContent = ''; return; }
    }
    err.textContent = body.error || 'That didn’t work.';
  };
}

// The page an invite link opens: a co-worker picks a user name and password for their own
// OpenBoard; a link for an account that already joined sets a new password.
async function showInvite(link) {
  $('.login')?.remove();
  const check = await postJSON('/api/invite', { invite: link, check: true }).catch(() => null);
  const info = check?.ok ? await check.json().catch(() => null) : null;
  const box = document.createElement('div');
  box.className = 'login';
  const field = (name, placeholder, type, auto, extra = '') => `<input class="field" type="${type}" name="${name}" placeholder="${placeholder}" autocomplete="${auto}" autocapitalize="off" spellcheck="false" ${extra}>`;
  const body = !info
    ? `<p>${check ? 'This invite link has expired or was replaced. Ask whoever sent it for a new one.' : 'The server can’t be reached.'}</p><button type="button" class="btn" style="height:34px" data-go="login">Go to sign in</button>`
    : info.reset
      ? `<p>Choose a new password for <b>${esc(info.name)}</b> (10 characters or more). Other browsers get signed out, and two-step sign-in turns off until you set it up again.</p>
        ${field('password', 'New password', 'password', 'new-password', 'required minlength="10" autofocus')}
        ${field('again', 'New password again', 'password', 'new-password', 'required')}
        <button class="btn primary" style="height:34px">Save and sign in</button>`
      : `<p>Welcome${info.label ? `, ${esc(info.label)}` : ''}. This is your own OpenBoard: your projects and work items are yours alone. Choose a user name and a password (10 characters or more).</p>
        ${field('name', 'User name', 'text', 'username', 'required autofocus')}
        ${field('password', 'Password', 'password', 'new-password', 'required minlength="10"')}
        ${field('again', 'Password again', 'password', 'new-password', 'required')}
        <button class="btn primary" style="height:34px">Create my account</button>`;
  box.innerHTML = `<form><img src="/icon.svg" alt=""><h1>OpenBoard</h1>${body}<p class="err" role="alert" style="color:var(--red);min-height:16px"></p></form>`;
  document.body.append(box);
  document.getElementById('app').classList.remove('loading');
  applyTheme(null);
  const form = box.querySelector('form');
  const err = box.querySelector('.err');
  const leave = () => { history.replaceState(null, '', location.pathname); box.remove(); start(); };
  box.querySelector('[data-go]')?.addEventListener('click', leave);
  form.onsubmit = async (e) => {
    e.preventDefault();
    if (!info) return leave();
    const v = Object.fromEntries(new FormData(form));
    if (v.password !== v.again) { err.textContent = 'The two passwords don’t match.'; return; }
    const button = form.querySelector('.btn.primary');
    button.disabled = true;
    const response = await postJSON('/api/invite', { invite: link, name: v.name || '', password: v.password }).catch(() => null);
    button.disabled = false;
    if (response?.ok) return leave();
    const answer = await response?.json().catch(() => ({})) || { error: 'The server can’t be reached.' };
    err.textContent = answer.error || 'That didn’t work.';
  };
}

// A reminder on the phone opens /#today or /#review.
function route() {
  const hash = location.hash.slice(1);
  // A calendar event links back to its work item: /#task=WEB-12.
  if (hash.startsWith('task=')) {
    const wanted = decodeURIComponent(hash.slice(5)).toUpperCase();
    const t = D.tasks.find((x) => ref(x).toUpperCase() === wanted);
    history.replaceState(null, '', location.pathname);
    if (t) openTask(t.id); else toast(`${wanted} isn’t on this board, or was deleted.`, true);
    return;
  }
  if (hash !== 'today' && hash !== 'review') return;
  view.todayOffset = 0;
  go('today');
  if (hash === 'review') openReview(0);
  history.replaceState(null, '', location.pathname);
}
addEventListener('hashchange', () => { if (location.hash.startsWith('#invite=')) showInvite(decodeURIComponent(location.hash.slice(8))); else if (D) route(); });

async function start() {
  // An invite link from the admin (/#invite=…): join, or set a new password.
  if (location.hash.startsWith('#invite=')) return showInvite(decodeURIComponent(location.hash.slice(8)));
  session = await fetch('/api/session').then((r) => r.json()).catch(() => ({}));
  if (session.token_required && !session.signed_in) return showLogin();
  await load();
  connect();
  route();
}

(async function boot() {
  applySettings();
  makeGrain();
  PROJECT_ICONS = await fetch('/icons/project-map.json').then((r) => r.json()).catch(() => ({}));
  addEventListener('resize', () => { if (D) render(); });
  start();
})();
