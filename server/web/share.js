// The read-only board behind a share link: what the server sends (already trimmed to the link's
// fields), drawn as lanes, and redrawn whenever the board changes.
'use strict';

const token = location.pathname.split('/')[2] || '';
const $ = (s) => document.querySelector(s);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
const ic = (name, cls = '') => `<i class="ic ${cls}" style="--i:url(/icons/ui/${name}.svg)"></i>`;
const TOKEN_HEX = { indigo: '#5856D6', blue: '#007AFF', teal: '#30B0C7', green: '#34C759', yellow: '#FFCC00', orange: '#FF9500', red: '#FF3B30', pink: '#FF2D55', purple: '#AF52DE', gray: '#8E8E93' };
const tokenVar = (t) => (TOKEN_HEX[t] ? `var(--${t})` : 'var(--gray)');
const PRIORITIES = ['none', 'low', 'medium', 'high', 'urgent'];
const PRIORITY_NAME = { none: 'No priority', low: 'Low', medium: 'Medium', high: 'High', urgent: 'Urgent' };
const PRIORITY_COLOR = { low: 'var(--blue)', medium: 'var(--yellow)', high: 'var(--orange)', urgent: 'var(--red)' };
const KIND_NAME = { task: 'Task', feature: 'Feature', improvement: 'Improvement', bug: 'Bug' };
const KIND_COLOR = { task: 'blue', feature: 'indigo', improvement: 'green', bug: 'red' };
const KIND_ICON = { task: 'square-check', feature: 'sparkles', improvement: 'square-arrow-up-right', bug: 'bug' };
const SHOWN = 60; // items per lane before "and N more"
let icons = {};
let live = false;

const dark = matchMedia('(prefers-color-scheme: dark)');
const applyDark = () => document.documentElement.classList.toggle('dark', dark.matches);
dark.addEventListener('change', applyDark);
applyDark();

function glyph(p) {
  const icon = p.icon || '';
  if (icon && !/^[\x00-\x7F]/.test(icon)) return `<span class="glyph">${esc(icon)}</span>`;
  const lucide = icons[icon] || icons[icon + '.fill'] || (Object.values(icons).includes(icon) ? icon : 'folder');
  return `<span class="glyph" style="color:${tokenVar(p.color)}"><i class="ic" style="--i:url(/icons/project/${lucide}.svg)"></i></span>`;
}
function prio(p) {
  if (p === 'urgent') return '<span class="prio urgent" title="Urgent"><b>!</b></span>';
  if (!p || p === 'none') return '';
  const level = PRIORITIES.indexOf(p);
  return `<span class="prio" title="${PRIORITY_NAME[p]}" style="--pc:${PRIORITY_COLOR[p]}">${[1, 2, 3].map((n) => `<i class="${n <= level ? 'on' : ''}"></i>`).join('')}</span>`;
}
const kind = (k) => (KIND_NAME[k] ? `<span class="kind" title="${KIND_NAME[k]}" style="width:15px;height:15px;border-radius:4px;background:color-mix(in srgb, ${tokenVar(KIND_COLOR[k])} 15%, transparent);color:${tokenVar(KIND_COLOR[k])}">${ic(KIND_ICON[k])}</span>` : '');
function statusIcon(s) {
  if (s === 'doing') return '<span class="status" title="In Progress"><span class="half"></span></span>';
  const icon = { backlog: 'circle-dashed', todo: 'circle', done: 'circle-check-big' }[s] || 'circle';
  const color = { backlog: 'var(--text-3)', todo: 'var(--text-2)', done: 'var(--indigo)' }[s] || 'var(--text-2)';
  return `<span class="status" style="color:${color}">${ic(icon)}</span>`;
}
function dueText(d) {
  const date = new Date(`${d}T00:00:00`);
  return date.toLocaleDateString(undefined, { month: 'short', day: 'numeric', ...(date.getFullYear() !== new Date().getFullYear() ? { year: 'numeric' } : {}) });
}

function card(t) {
  const top = [t.id ? `<span>${esc(t.id)}</span>` : '', t.kind ? kind(t.kind) : '', '<span style="flex:1"></span>', prio(t.priority)].join('');
  const chips = [];
  if (t.due) chips.push(`<span class="chip">${ic('calendar', 's11')}<span>${esc(dueText(t.due))}</span></span>`);
  if (t.module) chips.push(`<span class="chip">${ic('package', 's11')}<span>${esc(t.module)}</span></span>`);
  (t.labels || []).forEach((l) => chips.push(`<span class="chip"><i class="dot" style="background:${tokenVar(l.color)}"></i><span>${esc(l.name)}</span></span>`));
  const hasTop = t.id || t.kind || (t.priority && t.priority !== 'none');
  return `<div class="card ${t.done ? 'done' : ''}">${hasTop ? `<div class="top">${top}</div>` : ''}<div class="title">${esc(t.title)}</div>${chips.length ? `<div class="chips">${chips.join('')}</div>` : ''}</div>`;
}

function render(b) {
  const p = b.project;
  document.title = `${p.name} · OpenBoard`;
  const colors = p.theme_colors?.length ? p.theme_colors : [TOKEN_HEX[p.color] || TOKEN_HEX.gray];
  const root = document.documentElement.style;
  root.setProperty('--c1', colors[0]);
  root.setProperty('--c2', colors[1] || colors[0]);
  root.setProperty('--c3', colors[2] || colors[1] || colors[0]);
  const percent = b.total ? Math.round((b.done / b.total) * 100) : 0;
  const lanes = b.lanes.map((lane) => {
    const items = lane.items.slice(0, SHOWN).map(card).join('');
    const rest = lane.items.length > SHOWN ? `<div class="more">and ${lane.items.length - SHOWN} more</div>` : '';
    const hidden = lane.count && !lane.items.length ? `<div class="empty">${lane.count} done</div>` : '';
    return `<section class="lane" aria-label="${esc(lane.name)}"><div class="lane-head">${statusIcon(lane.status)}<span>${esc(lane.name)}</span><span class="n">${lane.count}</span></div>${items}${rest}${hidden}${!lane.count ? '<div class="empty">Nothing here</div>' : ''}</section>`;
  }).join('');
  const expires = b.expires ? ` · link works until ${new Date(b.expires * 1000).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' })}` : '';
  $('#board').innerHTML = `
    <header class="share-head">${glyph(p)}<h1>${esc(p.name)}</h1><span class="grow"></span>
      <div class="share-progress"><span>${b.done} of ${b.total} done</span><span class="bar"><i style="width:${percent}%"></i></span><span>${percent}%</span></div></header>
    <div class="lanes">${lanes}</div>
    <footer class="share-foot"><span class="live ${live ? '' : 'off'}"><i></i>${live ? 'Updates live' : 'Read-only'}</span><span>· a read-only view, shared from OpenBoard${expires}</span></footer>`;
}

function gone(text) {
  document.title = 'OpenBoard';
  $('#board').innerHTML = `<p class="share-note">${esc(text)}</p>`;
}

let loading = false, again = false;
async function load() {
  if (loading) { again = true; return; }
  loading = true;
  try {
    const response = await fetch(`/api/share/${encodeURIComponent(token)}`, { cache: 'no-store' });
    const body = await response.json().catch(() => ({}));
    if (!response.ok) { gone(body.error || 'This link has expired or was turned off.'); events?.close(); return; }
    render(body);
  } catch {
    // Offline for a moment: keep what's shown.
  } finally {
    loading = false;
    if (again) { again = false; load(); }
  }
}

let events = null;
function connect() {
  events = new EventSource(`/api/share/${encodeURIComponent(token)}/events`);
  events.addEventListener('revision', () => load());
  events.onopen = () => { live = true; load(); };
  events.onerror = () => { live = false; };
}

(async function start() {
  icons = await fetch('/icons/project-map.json').then((r) => r.json()).catch(() => ({}));
  await load();
  connect();
})();
