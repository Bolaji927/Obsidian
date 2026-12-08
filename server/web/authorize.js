// Connect an app (Claude on claude.ai, say) to an OpenBoard account by OAuth: sign in here as
// yourself (each person into their own account), then allow or turn down the app. The server
// checks everything again; this page only asks.
const params = new URLSearchParams(location.search);
const request = Object.fromEntries(['client_id', 'redirect_uri', 'response_type', 'code_challenge', 'code_challenge_method', 'state', 'scope', 'resource'].map((k) => [k, params.get(k) || '']));
const box = document.querySelector('.login form');
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
const post = (url, body) => fetch(url, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
const field = (name, placeholder, type, auto, extra = '') => `<input class="field" type="${type}" name="${name}" placeholder="${placeholder}" autocomplete="${auto}" autocapitalize="off" spellcheck="false" ${extra}>`;
let client = null;

function show(html) {
  box.innerHTML = `<img src="/icon.svg" alt=""><h1>OpenBoard</h1>${html}<p class="err" role="alert" style="color:var(--red);min-height:16px"></p>`;
  box.querySelector('[autofocus]')?.focus();
}
const fail = (text) => { box.querySelector('.err').textContent = text; };

function signIn(needCode = false) {
  show(`<p><b>${esc(client.name)}</b> wants to use your OpenBoard. Sign in first.</p>
    ${field('name', 'User name', 'text', 'username', 'required autofocus')}
    ${field('password', 'Password', 'password', 'current-password', 'required')}
    <div class="code" ${needCode ? '' : 'hidden'}>${field('code', '6-digit code', 'text', 'one-time-code', 'inputmode="numeric" maxlength="6"')}</div>
    <button class="btn primary" style="height:34px">Sign in</button>`);
  box.onsubmit = async (e) => {
    e.preventDefault();
    const v = Object.fromEntries(new FormData(box));
    const response = await post('/api/login', v).catch(() => null);
    if (response?.ok) return consent();
    const body = (await response?.json().catch(() => ({}))) || { error: 'The server can’t be reached.' };
    if (body.need_code) {
      const code = box.querySelector('.code');
      if (code.hidden) { code.hidden = false; code.querySelector('input').focus(); return; }
    }
    fail(body.error || 'That didn’t work.');
  };
}

async function consent() {
  const session = await fetch('/api/session').then((r) => r.json()).catch(() => ({}));
  if (!session.signed_in || session.via === 'app') return signIn();
  show(`<p>Allow <b>${esc(client.name)}</b> to use the OpenBoard of <b>${esc(session.user || 'this server')}</b>?</p>
    <p>It can read, add, and change your projects and work items, as you can, but not your login or tokens. It goes back to <b>${esc(client.host)}</b>. You can disconnect it any time in Settings › Security.</p>
    <button class="btn primary" style="height:34px" data-allow="1">Allow</button>
    <button type="button" class="btn" style="height:34px" data-allow="">Don’t allow</button>
    <button type="button" class="linkish" data-other>Not ${esc(session.user || 'you')}? Sign in as someone else</button>`);
  box.onsubmit = (e) => e.preventDefault();
  box.querySelectorAll('[data-allow]').forEach((b) => { b.onclick = () => answer(!!b.dataset.allow); });
  box.querySelector('[data-other]').onclick = async () => { await post('/api/logout', {}).catch(() => null); signIn(); };
}

async function answer(allow) {
  box.querySelectorAll('button').forEach((b) => { b.disabled = true; });
  const response = await post('/api/oauth/approve', { ...request, allow }).catch(() => null);
  const body = (await response?.json().catch(() => ({}))) || {};
  if (response?.ok && body.redirect) { location.href = body.redirect; return; }
  box.querySelectorAll('button').forEach((b) => { b.disabled = false; });
  fail(body.error_description || body.error || 'That didn’t work.');
}

(async () => {
  document.documentElement.classList.toggle('dark', matchMedia('(prefers-color-scheme: dark)').matches);
  const info = await fetch(`/api/oauth/client?${new URLSearchParams(request)}`).catch(() => null);
  const body = (await info?.json().catch(() => ({}))) || {};
  if (!info?.ok) return show(`<p>${esc(body.error_description || 'The server can’t be reached.')}</p>`);
  client = body;
  consent();
})();
