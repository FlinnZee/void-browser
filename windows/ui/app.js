'use strict';

const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];
const host = window.chrome && window.chrome.webview;
const send = (msg) => host && host.postMessage(msg);

const app = $('#app');
let state = window.__VOID__ || { tabs: [], active: null, nav: null, settings: {}, app: {} };
let overlay = null;      // 'cmd' | 'settings' | 'passwords' | 'menu' | 'morph' | null
let pending = null;      // data for a UI-initiated overlay, applied when the host opens it
let cmdMode = 'new';
let cmdItems = [];
let cmdSel = 0;
let completeSeq = 0;
let hist = [];
let dragging = null;

const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;

function svg(id) {
  return `<svg><use href="#i-${id}"/></svg>`;
}

function esc(s) {
  return String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}


function mode() {
  const s = state.settings;
  return s.folded ? 'compact' : (s.layout === 'horizontal' ? 'horizontal' : 'vertical');
}

function applyMode() {
  app.classList.remove('vertical', 'horizontal', 'compact');
  app.classList.add(mode());
}

function insets() {
  const r = $('#slot').getBoundingClientRect();
  return { l: r.left, t: r.top, r: innerWidth - r.right, b: innerHeight - r.bottom };
}

let lastInsets = '';
function reportLayout() {
  const i = insets();
  const key = JSON.stringify(i);
  if (key !== lastInsets) {
    lastInsets = key;
    send({ t: 'layout', insets: i });
  }
}


function letter(t) {
  const h = (t.host || t.title || '?').replace(/^www\./, '');
  return (h[0] || '?').toUpperCase();
}

function favHtml(t) {
  if (t.fav) return `<span class="fav has-img"><img src="void://ui/fav/${esc(t.fav)}" alt=""></span>`;
  const hue = [...(t.host || 'x')].reduce((a, c) => (a * 31 + c.charCodeAt(0)) % 360, 7);
  return `<span class="fav" style="background:hsl(${hue} 45% 62%)">${esc(letter(t))}</span>`;
}

function tabHtml(t) {
  const snd = t.audio ? `<button class="snd" data-mute title="${t.muted ? 'Unmute' : 'Mute'}">${svg(t.muted ? 'muted' : 'audio')}</button>` : '';
  return `${favHtml(t)}<span class="ttl">${esc(t.title || t.url || 'New tab')}</span>${snd}<button class="x" title="Close (Ctrl+W)">${svg('x')}</button><i class="read"></i><i class="bar"></i>`;
}

function rowClass(t, base) {
  return [base, t.active && 'active', t.private && 'private', t.loading && 'loading', t.life].filter(Boolean).join(' ');
}

const nodes = new Map();

function renderTabs() {
  const list = $('#tabs');
  const pins = $('#pinned');
  const before = new Map();
  for (const [id, el] of nodes) before.set(id, el.getBoundingClientRect());

  const seen = new Set();
  const normal = [];
  const pinned = [];
  for (const t of state.tabs) {
    seen.add(t.id);
    let el = nodes.get(t.id);
    const kind = t.pinned ? 'pin' : 'tab';
    const sig = JSON.stringify([t.title, t.url, t.fav, t.audio, t.muted, t.pinned]);
    if (!el || el.dataset.kind !== kind) {
      el?.remove();
      el = document.createElement(t.pinned ? 'div' : 'li');
      el.dataset.id = t.id;
      el.dataset.kind = kind;
      el.dataset.fresh = '1';
      nodes.set(t.id, el);
    }
    if (el.dataset.sig !== sig) {
      el.innerHTML = t.pinned ? `${favHtml(t)}<i class="bar"></i>` : tabHtml(t);
      el.dataset.sig = sig;
      el.title = t.title || t.url;
    }
    el.className = rowClass(t, kind);
    const bar = $('.bar', el);
    if (bar) bar.style.transform = `scaleX(${t.loading ? Math.max(0.08, t.progress) : 1})`;
    const read = $('.read', el);
    if (read) read.style.transform = `scaleX(${t.scroll || 0})`;
    (t.pinned ? pinned : normal).push(el);
  }
  for (const [id, el] of nodes) {
    if (!seen.has(id)) {
      nodes.delete(id);
      el.remove();
    }
  }
  if (!dragging) {
    syncChildren(list, normal);
    syncChildren(pins, pinned);
  }

  // FLIP: rows that moved slide from where they were; new rows reveal.
  if (reduced) return;
  for (const [id, el] of nodes) {
    if (dragging && dragging.el === el) continue;
    if (el.dataset.fresh) {
      delete el.dataset.fresh;
      if (before.size) {
        el.animate([
          { opacity: 0, transform: 'translateX(-8px)', clipPath: 'inset(0 100% 0 0)' },
          { opacity: 1, transform: 'none', clipPath: 'inset(0 0 0 0)' },
        ], { duration: 140, easing: 'cubic-bezier(.16,1,.3,1)' });
      }
      continue;
    }
    const a = before.get(id);
    if (!a) continue;
    const b = el.getBoundingClientRect();
    const dx = a.left - b.left;
    const dy = a.top - b.top;
    if (Math.abs(dx) > 0.5 || Math.abs(dy) > 0.5) {
      el.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: 'none' }],
        { duration: 220, easing: 'cubic-bezier(.16,1,.3,1)' });
    }
  }
}

function syncChildren(parent, els) {
  els.forEach((el, i) => {
    if (parent.children[i] !== el) parent.insertBefore(el, parent.children[i] || null);
  });
  while (parent.children.length > els.length) parent.lastElementChild.remove();
}

function onTabPointer(e) {
  const el = e.target.closest('[data-id]');
  if (!el) return;
  const id = Number(el.dataset.id);
  if (e.button === 1) {
    e.preventDefault();
    send({ t: 'close', id });
    return;
  }
  if (e.button !== 0) return;
  if (e.target.closest('.x')) return send({ t: 'close', id });
  if (e.target.closest('[data-mute]')) return send({ t: 'mute', id });
  if (el.dataset.kind === 'pin') return send({ t: 'switch', id });

  const horizontal = app.classList.contains('horizontal');
  const axis = (r) => (horizontal ? r.left : r.top);
  const length = (r) => (horizontal ? r.width : r.height);
  const start = horizontal ? e.clientX : e.clientY;
  const base = axis(el.getBoundingClientRect());
  let offset = 0;
  let moved = false;
  el.setPointerCapture(e.pointerId);
  const move = (ev) => {
    const pos = horizontal ? ev.clientX : ev.clientY;
    if (!moved && Math.abs(pos - start) < 5) return;
    if (!moved) {
      moved = true;
      dragging = { el, id };
      el.classList.add('dragging');
    }
    const desired = base + (pos - start);
    const size = length(el.getBoundingClientRect());
    const centre = desired + size / 2;
    const mid = (n) => { const b = n.getBoundingClientRect(); return axis(b) + length(b) / 2; };
    const next = el.nextElementSibling;
    const prev = el.previousElementSibling;
    // Swap with a neighbour once the dragged row's centre passes its midpoint.
    if (next && centre > mid(next)) flipSwap(next, () => el.parentElement.insertBefore(next, el));
    else if (prev && centre < mid(prev)) flipSwap(prev, () => el.parentElement.insertBefore(el, prev));
    const natural = axis(el.getBoundingClientRect()) - offset;
    offset = desired - natural;
    el.style.transform = horizontal ? `translateX(${offset}px)` : `translateY(${offset}px)`;
  };
  const up = () => {
    el.removeEventListener('pointermove', move);
    el.removeEventListener('pointerup', up);
    el.removeEventListener('pointercancel', up);
    if (!moved) return send({ t: 'switch', id });
    el.classList.remove('dragging');
    const from = el.style.transform;
    el.style.transform = '';
    if (!reduced) el.animate([{ transform: from }, { transform: 'none' }], { duration: 220, easing: 'cubic-bezier(.16,1,.3,1)' });
    const order = [...$('#tabs').children].map((n) => Number(n.dataset.id));
    const pinnedCount = state.tabs.filter((t) => t.pinned).length;
    dragging = null;
    send({ t: 'move', id, to: pinnedCount + order.indexOf(id) });
  };
  el.addEventListener('pointermove', move);
  el.addEventListener('pointerup', up);
  el.addEventListener('pointercancel', up);
}

function flipSwap(other, swap) {
  const a = other.getBoundingClientRect();
  swap();
  const b = other.getBoundingClientRect();
  if (reduced) return;
  other.animate([{ transform: `translate(${a.left - b.left}px, ${a.top - b.top}px)` }, { transform: 'none' }],
    { duration: 180, easing: 'cubic-bezier(.16,1,.3,1)' });
}


function renderNav() {
  const n = state.nav;
  const omni = $('#omni');
  omni.classList.toggle('has-url', !!(n && n.url));
  omni.classList.toggle('loading', !!(n && n.loading));
  omni.classList.toggle('private', !!(n && n.private));
  $('.lead', omni).textContent = n ? n.lead : '';
  $('.site', omni).textContent = n ? n.site : '';
  $('.rest', omni).textContent = n ? n.rest : '';
  const active = state.tabs.find((t) => t.active);
  $('.load', omni).style.transform = `scaleX(${active && active.loading ? Math.max(0.08, active.progress) : 1})`;

  $('#back').disabled = !(n && n.back);
  $('#fwd').disabled = !(n && n.fwd);
  $('#reload use').setAttribute('href', n && n.loading ? '#i-stop' : '#i-reload');
  $('#reload').title = n && n.loading ? 'Stop' : 'Reload (Ctrl+R)';

  const sh = $('#shield');
  const off = state.settings.shield === 'off';
  const paused = !!(n && n.paused);
  sh.classList.toggle('off', off);
  sh.classList.toggle('paused', paused);
  $('use', sh).setAttribute('href', off || paused ? '#i-shield-off' : '#i-shield');
  const count = n ? n.blocked : 0;
  const c = $('.count', sh);
  c.textContent = count > 99 ? '99+' : count;
  c.classList.toggle('show', count > 0 && !off && !paused);
  sh.title = off ? 'Shield is off' : paused ? `Shield paused on ${n.host}. Click to resume.` : `Shield: ${count} blocked on this page. Click to pause for this site.`;
  sh.hidden = !n;

  $('#caps .title').textContent = active ? (active.title || '') : '';
  document.title = active ? `${active.title} - Void` : 'Void';

  const a = state.app;
  app.classList.toggle('max', !!a.max);
  $('[data-win="max"] use').setAttribute('href', a.max ? '#i-restore' : '#i-max');
  $('[data-win="max"]').title = a.max ? 'Restore' : 'Maximize';
  app.classList.toggle('no-fill', !state.settings.progressFill);
  $('#empty').hidden = state.tabs.length > 0;

  const pill = $('#update-pill');
  pill.hidden = !a.updateReady;
  pill.textContent = a.updateReady ? `Restart for ${a.updateReady}` : '';
  $('#fold').title = state.settings.folded ? 'Show sidebar (Ctrl+B)' : 'Hide sidebar (Ctrl+B)';

  const theme = state.settings.theme || 'dark';
  if (document.documentElement.dataset.theme !== theme) document.documentElement.dataset.theme = theme;
  renderOffer();
}

function renderOffer() {
  const o = state.offer;
  const bar = $('#offer');
  const had = app.classList.contains('has-offer');
  if (o) {
    const who = o.username ? `<b>${esc(o.username)}</b> on ${esc(o.host)}` : `<b>${esc(o.host)}</b>`;
    $('.offer-text', bar).innerHTML = (o.update ? `Update the saved password for ${who}?` : `Save password for ${who}?`) +
      (o.bitwarden ? '<span>to Bitwarden</span>' : '');
    $('[data-offer="save"]', bar).textContent = o.update ? 'Update' : 'Save';
  }
  bar.hidden = !o;
  app.classList.toggle('has-offer', !!o);
  if (had !== !!o && !overlay) requestAnimationFrame(reportLayout);
}

function renderSettings() {
  const s = state.settings;
  const a = state.app;
  for (const seg of $$('#settings .seg')) {
    const key = seg.dataset.set;
    const val = key ? String(s[key]) : s.layout;
    for (const b of seg.children) b.classList.toggle('on', b.dataset.v === val);
  }
  for (const t of $$('#settings .toggle')) t.classList.toggle('on', !!s[t.dataset.set]);
  $('#never-list').innerHTML = (s.neverSave || []).length
    ? `<p class="note">Never offer to save on:</p>${s.neverSave.map((o) => `<span class="chip">${esc(o.replace(/^https?:\/\//, ''))}<button data-unnever="${esc(o)}" title="Remove">${svg('x')}</button></span>`).join('')}`
    : '';
  $('#paused-list').innerHTML = (s.paused || []).length
    ? `<p class="note">Shield is paused on:</p>${s.paused.map((h) => `<span class="chip">${esc(h)}<button data-unpause="${esc(h)}" title="Resume">${svg('x')}</button></span>`).join('')}`
    : '';
  $('#about-version').textContent = a.version || '';
  $('#about-credit').textContent = a.credit || '';
  $('#about-meta').textContent = `${a.copyright || ''} · MIT License · WebView2 ${a.engine || ''}`;
  $('#install-row').hidden = !!a.installed;
  const st = $('#update-status');
  st.textContent = a.updateReady ? `Version ${a.updateReady} is ready` : a.updateNote ? 'Last check failed' : `Version ${a.version}`;
  $('#check-updates').textContent = a.updateReady ? 'Restart now' : 'Check now';
}

let installShown = false;
function render() {
  renderTabs();
  renderNav();
  renderSettings();
  if (state.app.askInstall && !installShown) {
    installShown = true;
    toast('Install Void for this user?', [
      { label: 'Install', primary: true, run: () => send({ t: 'install' }) },
      { label: 'Not now', run: () => send({ t: 'portable' }) },
    ], 0);
  }
}


function showSnap(src) {
  const img = $('#snap');
  if (src === 'keep') return Promise.resolve(!img.hidden);
  if (!src) {
    img.hidden = true;
    return Promise.resolve(false);
  }
  img.src = src;
  img.hidden = false;
  return img.decode().then(() => true, () => true);
}

function hideSnap() {
  const img = $('#snap');
  img.hidden = true;
  img.removeAttribute('src');
}

async function hostOpened(what, snap) {
  await showSnap(snap);
  send({ t: 'hide' });
  const kind = ['settings', 'menu', 'passwords'].includes(what) ? what : 'cmd';
  if (overlay && overlay !== kind) closeSections();
  overlay = kind;
  app.classList.add('dim');
  if (what === 'menu') {
    app.classList.remove('dim');
    openMenu();
    return;
  }
  if (what === 'settings') {
    renderSettings();
    reveal($('#settings'));
    return;
  }
  if (what === 'passwords') {
    openPasswords();
    return;
  }
  openCmd(what);
}

function reveal(section) {
  section.hidden = false;
  requestAnimationFrame(() => requestAnimationFrame(() => section.classList.add('open')));
}

function closeSections() {
  for (const s of $$('.overlay')) {
    s.classList.remove('open');
    s.hidden = true;
  }
}

function closeOverlay() {
  if (!overlay || overlay === 'morph') return;
  if (overlay === 'passwords') maskAll();
  overlay = null;
  app.classList.remove('dim');
  const open = $$('.overlay.open');
  for (const s of open) s.classList.remove('open');
  setTimeout(() => {
    if (overlay) return;
    closeSections();
    send({ t: 'thaw', insets: insets() });
  }, reduced ? 0 : 140);
}

async function morph(msg) {
  overlay = 'morph';
  closeSections();
  app.classList.remove('dim');
  await showSnap(msg.snap);
  send({ t: 'hide' });
  state.settings.layout = msg.layout;
  state.settings.folded = msg.folded;
  const done = () => {
    overlay = null;
    lastInsets = '';
    send({ t: 'thaw', insets: insets() });
  };
  if (document.startViewTransition && !reduced) {
    const vt = document.startViewTransition(() => { applyMode(); renderTabs(); });
    vt.finished.then(done, done);
  } else {
    applyMode();
    renderTabs();
    done();
  }
}


const looksLikeUrl = (q) => /^[a-z][a-z0-9+.-]*:\S+$/i.test(q) || (/^[^\s/?#]+\.[a-z]{2,}([/:?#]\S*)?$/i.test(q)) || /^localhost(:\d+)?(\/\S*)?$/i.test(q);

function openCmd(m) {
  cmdMode = m === 'edit' && state.active == null ? 'new' : m;
  const box = $('#cmd');
  box.classList.toggle('private-mode', cmdMode === 'private');
  $('.cmd-mode', box).textContent = { edit: 'this tab', new: 'new tab', private: 'private', tabs: 'tabs', history: 'history' }[cmdMode] || '';
  const input = $('#cmd-input');
  const active = state.tabs.find((t) => t.active);
  input.value = cmdMode === 'edit' && active ? active.url : '';
  input.placeholder = cmdMode === 'tabs' ? 'Find an open tab' : cmdMode === 'history' ? 'Search history' : 'Search or enter address';
  hist = [];
  if (cmdMode === 'history') send({ t: 'recent' });
  reveal(box);
  input.focus();
  input.select();
  updateCmd();
}

function cmdQuery() {
  return $('#cmd-input').value.trim();
}

function updateCmd() {
  const q = cmdQuery();
  const ql = q.toLowerCase();
  const items = [];
  if (q && cmdMode !== 'tabs' && cmdMode !== 'history') {
    const url = looksLikeUrl(q);
    items.push({ kind: 'go', icon: url ? 'globe' : 'search', title: url ? q : `Search for “${q}”`, sub: url ? '' : state.settings.engine, key: cmdMode === 'edit' ? 'Enter' : 'Open' });
  }
  if (cmdMode !== 'history') {
    const tabs = state.tabs.filter((t) => !t.active || cmdMode === 'tabs').filter((t) => !ql || (t.title || '').toLowerCase().includes(ql) || (t.url || '').toLowerCase().includes(ql));
    for (const t of tabs.slice(0, cmdMode === 'tabs' ? 50 : 4)) items.push({ kind: 'tab', id: t.id, icon: 'switch', title: t.title || t.url, sub: t.url, key: 'Switch to tab' });
  }
  const found = cmdMode === 'history' && !q ? hist : hist.filter((h) => !ql || h.url.toLowerCase().includes(ql) || (h.title || '').toLowerCase().includes(ql));
  for (const h of found) {
    if (items.some((i) => i.sub === h.url)) continue;
    items.push({ kind: 'url', url: h.url, icon: 'clock', title: h.title || h.url, sub: h.url, key: 'Open' });
  }
  cmdItems = items.slice(0, 40);
  cmdSel = Math.min(cmdSel, Math.max(0, cmdItems.length - 1));
  if (q && cmdItems.length && cmdItems[0].kind === 'go') cmdSel = 0;
  drawCmd();
}

function drawCmd() {
  $('#cmd-list').innerHTML = cmdItems.map((it, i) =>
    `<li data-i="${i}" class="${i === cmdSel ? 'sel' : ''}" style="--i:${i}">${svg(it.icon)}<span class="t">${esc(it.title)}</span><span class="u">${esc(it.sub || '')}</span><span class="k">${esc(it.key)}</span></li>`
  ).join('');
  const sel = $('#cmd-list .sel');
  if (sel) sel.scrollIntoView({ block: 'nearest' });
}

function moveSel(d) {
  if (!cmdItems.length) return;
  cmdSel = (cmdSel + d + cmdItems.length) % cmdItems.length;
  for (const li of $$('#cmd-list li')) li.classList.toggle('sel', Number(li.dataset.i) === cmdSel);
  $('#cmd-list .sel')?.scrollIntoView({ block: 'nearest' });
}

function runItem(it, newTab) {
  if (!it) return;
  const m = newTab ? (cmdMode === 'private' ? 'private' : 'new') : cmdMode === 'tabs' || cmdMode === 'history' ? 'new' : cmdMode;
  closeOverlay();
  if (it.kind === 'tab') send({ t: 'switch', id: it.id });
  else if (it.kind === 'url') send({ t: 'nav', input: it.url, mode: m === 'edit' ? 'edit' : m });
  else send({ t: 'nav', input: cmdQuery(), mode: m });
}

$('#cmd-input').addEventListener('input', () => {
  cmdSel = 0;
  updateCmd();
  const q = cmdQuery();
  if (q.length >= 1 && cmdMode !== 'tabs') send({ t: 'complete', q, seq: ++completeSeq });
});

$('#cmd-input').addEventListener('keydown', (e) => {
  if (e.key === 'ArrowDown') { e.preventDefault(); moveSel(1); }
  else if (e.key === 'ArrowUp') { e.preventDefault(); moveSel(-1); }
  else if (e.key === 'Enter') {
    e.preventDefault();
    const it = cmdItems[cmdSel] || (cmdQuery() ? { kind: 'go' } : null);
    if (it) runItem(it, e.altKey);
  } else if (e.key === 'Escape') { e.preventDefault(); closeOverlay(); }
});

$('#cmd-list').addEventListener('pointerdown', (e) => {
  const li = e.target.closest('li');
  if (li) { e.preventDefault(); runItem(cmdItems[Number(li.dataset.i)], e.button === 1); }
});

$('#cmd').addEventListener('pointerdown', (e) => { if (e.target.id === 'cmd') closeOverlay(); });
$('#settings').addEventListener('pointerdown', (e) => { if (e.target.id === 'settings') closeOverlay(); });
$('#menu').addEventListener('pointerdown', (e) => { if (e.target.id === 'menu') closeOverlay(); });
$('#passwords').addEventListener('pointerdown', (e) => { if (e.target.id === 'passwords') closeOverlay(); });


function openMenu() {
  const { id, x, y } = pending || {};
  pending = null;
  const t = state.tabs.find((t) => t.id === id);
  if (!t) return closeOverlay();
  const items = [
    { label: t.pinned ? 'Unpin' : 'Pin', icon: 'pin', run: () => send({ t: 'pin', id }) },
    { label: 'Duplicate', icon: 'copy', run: () => { send({ t: 'switch', id }); send({ t: 'cmd', name: 'duplicate' }); } },
    { label: t.muted ? 'Unmute' : 'Mute', icon: t.muted ? 'audio' : 'muted', run: () => send({ t: 'mute', id }) },
    { label: 'Copy address', icon: 'globe', run: () => navigator.clipboard.writeText(t.url).then(() => toast('Address copied')) },
    { sep: true },
    { label: 'Close', icon: 'x', run: () => send({ t: 'close', id }) },
  ];
  const box = $('#menu .menu-box');
  box.innerHTML = items.map((it, i) => it.sep ? '<li class="sep"></li>' : `<li data-i="${i}">${svg(it.icon)}<span>${esc(it.label)}</span></li>`).join('');
  box.onclick = (e) => {
    const li = e.target.closest('li[data-i]');
    if (!li) return;
    const it = items[Number(li.dataset.i)];
    closeOverlay();
    it.run();
  };
  box.style.left = `${Math.min(x, innerWidth - 220)}px`;
  box.style.top = `${Math.min(y, innerHeight - 220)}px`;
  reveal($('#menu'));
}

for (const area of [$('#tabs'), $('#pinned')]) {
  area.addEventListener('pointerdown', onTabPointer);
  area.addEventListener('auxclick', (e) => e.preventDefault());
  area.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    const el = e.target.closest('[data-id]');
    if (!el) return;
    pending = { id: Number(el.dataset.id), x: e.clientX, y: e.clientY };
    send({ t: 'overlay', what: 'menu' });
  });
}


const pw = { items: [], bw: { state: 'out' }, q: '', connect: false, server: 'bitwarden.com', provider: null, bwKey: '', timers: new Map(), animate: false };
const PROVIDERS = { 0: 'Authenticator app', 1: 'Email', 3: 'YubiKey' };
const SOURCE = { pc: 'This PC', bitwarden: 'Bitwarden', org: 'Organization' };
const MASK = '••••••••••';

function openPasswords() {
  pw.q = '';
  pw.animate = true;
  $('#pw-search').value = '';
  $('#pw-form').hidden = true;
  renderPasswords();
  reveal($('#passwords'));
  send({ t: 'pw', op: 'list' });
  $('#pw-search').focus();
}

function onPw(m) {
  if (m.op === 'list') {
    pw.items = m.items || [];
    pw.bw = m.bw || { state: 'out' };
    if (pw.bw.state !== 'out') pw.connect = false;
    renderPasswords();
  } else if (m.op === 'secret') {
    showSecret(m.id, m.password);
  } else if (m.op === 'importing') {
    toast('Importing passwords');
  } else if (m.op === 'imported') {
    const from = m.format && m.format !== 'CSV' ? ` from a ${m.format} export` : '';
    const skipped = m.skipped ? `, ${m.skipped} skipped` : '';
    toast(`Imported ${m.saved} passwords${from}${skipped}. The file still holds them in plain text.`, [
      { label: 'Delete file', primary: true, run: () => send({ t: 'pw', op: 'shred' }) },
      { label: 'Keep', run: () => {} },
    ], 0);
  }
}

function ago(t) {
  const s = Math.max(0, Date.now() / 1000 - t);
  if (s < 60) return 'synced just now';
  if (s < 3600) return `synced ${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `synced ${Math.floor(s / 3600)} h ago`;
  return `synced ${Math.floor(s / 86400)} d ago`;
}

function renderPasswords() {
  renderBw();
  for (const t of pw.timers.values()) clearTimeout(t);
  pw.timers.clear();
  const q = pw.q.toLowerCase();
  const items = pw.items.filter((i) => !q || [i.host, i.username, i.name, i.origin].some((v) => (v || '').toLowerCase().includes(q)));
  $('#pw-list').innerHTML = items.map((it, n) => {
    const local = it.source === 'pc';
    const edit = local ? `<button class="ib" data-act="edit" title="Edit">${svg('edit')}</button><button class="ib" data-act="delete" title="Delete">${svg('trash')}</button>` : '';
    return `<li class="pw-row" data-id="${esc(it.id)}"${pw.animate ? ` style="--i:${n}"` : ' style="animation:none"'}>${favHtml({ host: it.host, title: it.host })}` +
      `<div class="pw-who"><span class="pw-host">${esc(it.host)}</span><span class="pw-user">${esc(it.username || it.name || '')}</span></div>` +
      `<span class="pw-src ${it.source}">${SOURCE[it.source] || ''}</span><span class="pw-pass">${MASK}</span>` +
      `<div class="pw-acts"><button class="ib" data-act="reveal" title="Show password">${svg('eye')}</button>` +
      `<button class="ib" data-act="user" title="Copy username">${svg('user')}</button>` +
      `<button class="ib" data-act="copy" title="Copy password">${svg('copy')}</button>${edit}</div></li>`;
  }).join('');
  pw.animate = false;
  $('#pw-empty').hidden = pw.items.length > 0;
}

function hideSecret(row, id) {
  const el = $('.pw-pass', row);
  el.textContent = MASK;
  el.classList.remove('shown');
  $('[data-act="reveal"] use', row).setAttribute('href', '#i-eye');
  clearTimeout(pw.timers.get(id));
  pw.timers.delete(id);
}

function showSecret(id, password) {
  const row = $(`.pw-row[data-id="${CSS.escape(id)}"]`);
  if (!row || overlay !== 'passwords') return;
  const el = $('.pw-pass', row);
  el.textContent = password;
  el.classList.add('shown');
  $('[data-act="reveal"] use', row).setAttribute('href', '#i-eye-off');
  clearTimeout(pw.timers.get(id));
  pw.timers.set(id, setTimeout(() => hideSecret(row, id), 20000));
}

function maskAll() {
  for (const row of $$('.pw-row')) hideSecret(row, row.dataset.id);
  for (const i of $$('#passwords input[type=password]')) i.value = '';
}

function formField(name) {
  return $('#pw-form').elements.namedItem(name);
}

function editLogin(it) {
  const f = $('#pw-form');
  f.hidden = false;
  f.dataset.was = it ? it.id : '';
  formField('origin').value = it ? it.origin : '';
  formField('username').value = it ? it.username : '';
  formField('password').value = '';
  formField('password').placeholder = it ? 'New password (leave empty to keep it)' : 'Password';
  formField('note').value = it ? it.note || '' : '';
  (it ? formField('password') : formField('origin')).focus();
}

$('#pw-list').addEventListener('click', (e) => {
  const b = e.target.closest('[data-act]');
  const row = e.target.closest('.pw-row');
  if (!b || !row) return;
  const id = row.dataset.id;
  switch (b.dataset.act) {
    case 'reveal':
      if ($('.pw-pass', row).classList.contains('shown')) hideSecret(row, id);
      else send({ t: 'pw', op: 'reveal', id });
      break;
    case 'user':
      send({ t: 'pw', op: 'copy', what: 'username', id });
      break;
    case 'copy':
      send({ t: 'pw', op: 'copy', what: 'password', id });
      break;
    case 'edit':
      editLogin(pw.items.find((i) => i.id === id));
      break;
    case 'delete':
      if (!b.classList.contains('confirm')) {
        b.classList.add('confirm');
        b.title = 'Click again to delete';
        setTimeout(() => { b.classList.remove('confirm'); b.title = 'Delete'; }, 3000);
        return;
      }
      send({ t: 'pw', op: 'delete', id });
      break;
  }
});

$('#pw-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const f = e.target;
  let origin = formField('origin').value.trim();
  if (origin && !/^[a-z]+:\/\//i.test(origin)) origin = `https://${origin}`;
  send({
    t: 'pw', op: 'save', was: f.dataset.was || '', origin,
    username: formField('username').value.trim(),
    password: formField('password').value,
    note: formField('note').value,
  });
  formField('password').value = '';
  f.hidden = true;
});
$('#pw-form [data-cancel]').onclick = () => {
  formField('password').value = '';
  $('#pw-form').hidden = true;
};
$('#pw-add').onclick = () => editLogin(null);
$('#pw-import').onclick = () => send({ t: 'pw', op: 'import' });
$('#pw-export').onclick = () => toast('The exported file holds your passwords in plain text.', [
  { label: 'Export', primary: true, run: () => send({ t: 'pw', op: 'export' }) },
  { label: 'Cancel', run: () => {} },
], 0);
$('#pw-search').addEventListener('input', (e) => {
  pw.q = e.target.value.trim();
  renderPasswords();
});

function bwMeta(b) {
  if (b.state === 'open') {
    const failed = b.failed ? ` · ${b.failed} could not be read` : '';
    return `${b.email} · ${b.count} logins · ${b.synced ? ago(b.synced) : 'not synced yet'}${failed}`;
  }
  if (b.state === 'locked') return `${b.email} · locked`;
  if (b.state === 'out') return 'Use the logins in your Bitwarden vault on any site.';
  return b.email || '';
}

function bwHead(actions = '') {
  return `<div class="bw-head"><span class="bw-mark">${svg('lock')}</span><div><b>Bitwarden</b><span class="bw-meta"></span></div>${actions}</div>`;
}

function bwHtml(b) {
  const step = b.step || {};
  if (b.state === 'busy') {
    return bwHead() + `<div class="bw-body"><div class="bw-busy"><span class="spin"></span>${esc(b.busy)}</div></div>`;
  }
  if (b.state === 'open') {
    return bwHead(`<button class="ib" data-bw="sync" title="Sync now">${svg('sync')}</button>` +
      `<button class="ib" data-bw="lock" title="Lock">${svg('lock')}</button><button class="btn" data-bw="signout">Sign out</button>`);
  }
  if (b.state === 'locked') {
    const unlock = b.hello
      ? '<button class="btn accent" data-bw="hello">Unlock with Windows Hello</button>'
      : '<input class="field" id="bw-pass" type="password" placeholder="Master password"><button class="btn accent" data-bw="unlock">Unlock</button>';
    return bwHead('<button class="btn" data-bw="signout">Sign out</button>') + `<div class="bw-body"><div class="bw-row">${unlock}</div></div>`;
  }
  if (b.state === 'step' && step.kind === 'device') {
    return bwHead() + `<div class="bw-body"><p class="note">Bitwarden emailed you a code to confirm this new device.</p>` +
      `<div class="bw-row"><input class="field code" id="bw-code" inputmode="numeric" autocomplete="one-time-code" placeholder="Code">` +
      `<button class="btn accent" data-bw="device">Verify</button><button class="btn" data-bw="cancel">Cancel</button></div></div>`;
  }
  if (b.state === 'step') {
    const providers = (step.providers || []).filter((p) => p in PROVIDERS);
    if (!providers.length) {
      return bwHead() + `<div class="bw-body"><p class="note">This account only allows two-step login methods Void does not support yet, such as Duo or a security key. Add an authenticator app or email in your Bitwarden settings to sign in here.</p>` +
        `<div class="bw-row"><button class="btn" data-bw="cancel">Back</button></div></div>`;
    }
    const sel = providers.includes(pw.provider) ? pw.provider : providers[0];
    const seg = providers.length > 1
      ? `<div class="seg" data-provider>${providers.map((p) => `<button data-v="${p}" class="${p === sel ? 'on' : ''}">${PROVIDERS[p]}</button>`).join('')}</div>`
      : '';
    const say = { 0: 'Enter the 6-digit code from your authenticator app.', 1: 'Enter the code Bitwarden emailed you.', 3: 'Touch your YubiKey to type its code.' }[sel];
    const email = sel === 1 ? '<button class="btn" data-bw="email">Send code</button>' : '';
    const cls = sel === 3 ? 'field' : 'field code';
    return bwHead() + `<div class="bw-body">${seg}<p class="note">${say}</p><div class="bw-row">` +
      `<input class="${cls}" id="bw-code" autocomplete="one-time-code" placeholder="Code">` +
      `<button class="btn accent" data-bw="code" data-provider-id="${sel}">Verify</button>${email}<button class="btn" data-bw="cancel">Cancel</button></div></div>`;
  }
  if (!pw.connect) return bwHead('<button class="btn accent" data-bw="connect">Connect</button>');
  const servers = [['bitwarden.com', 'bitwarden.com'], ['bitwarden.eu', 'bitwarden.eu'], ['self', 'Self-hosted']];
  return bwHead() + `<div class="bw-body">` +
    `<div class="seg" data-server>${servers.map(([v, l]) => `<button data-v="${v}" class="${v === pw.server ? 'on' : ''}">${l}</button>`).join('')}</div>` +
    (pw.server === 'self' ? '<input class="field" id="bw-url" placeholder="https://vault.example.com" spellcheck="false">' : '') +
    '<input class="field" id="bw-email" type="email" placeholder="Email" spellcheck="false">' +
    '<input class="field" id="bw-pass" type="password" placeholder="Master password">' +
    '<div class="bw-row"><button class="btn accent" data-bw="signin">Sign in</button><button class="btn" data-bw="close">Cancel</button></div>' +
    '<p class="note">Your master password stays on this PC. Void derives your keys here, the same way the Bitwarden apps do, and keeps your vault in memory only while it is unlocked. Two-step login with an authenticator app, email or YubiKey works. Duo and security keys are not supported yet.</p></div>';
}

function renderBw() {
  const b = pw.bw;
  const step = b.step || {};
  const key = [b.state, b.busy, step.kind, (step.providers || []).join(), pw.connect, pw.server, pw.provider, b.hello, b.email].join('|');
  const box = $('#bw');
  if (key !== pw.bwKey) {
    pw.bwKey = key;
    const keep = new Map($$('input', box).map((i) => [i.id, i.value]));
    box.innerHTML = bwHtml(b) + '<div class="bw-err" hidden></div>';
    for (const i of $$('input', box)) if (keep.has(i.id)) i.value = keep.get(i.id);
    const first = $$('input', box).find((i) => !i.value);
    if (first && overlay === 'passwords') first.focus();
  }
  $('.bw-meta', box).textContent = bwMeta(b);
  const err = $('.bw-err', box);
  err.textContent = b.error || '';
  err.hidden = !b.error;
}

$('#bw').addEventListener('click', (e) => {
  const server = e.target.closest('[data-server] button');
  if (server) {
    pw.server = server.dataset.v;
    return renderBw();
  }
  const provider = e.target.closest('[data-provider] button');
  if (provider) {
    pw.provider = Number(provider.dataset.v);
    return renderBw();
  }
  const b = e.target.closest('[data-bw]');
  if (!b) return;
  const val = (id) => ($(`#${id}`)?.value || '').trim();
  const pass = $('#bw-pass');
  switch (b.dataset.bw) {
    case 'connect': pw.connect = true; renderBw(); break;
    case 'close': pw.connect = false; renderBw(); break;
    case 'signin': {
      const host = pw.server === 'self' ? val('bw-url') : pw.server;
      if (!host || !val('bw-email') || !pass.value) return toast('Enter the server, your email and master password');
      send({ t: 'pw', op: 'bw-signin', server: host, email: val('bw-email'), password: pass.value });
      pass.value = '';
      break;
    }
    case 'code':
      send({ t: 'pw', op: 'bw-code', provider: Number(b.dataset.providerId), code: val('bw-code') });
      break;
    case 'device':
      send({ t: 'pw', op: 'bw-code', code: val('bw-code') });
      break;
    case 'email': send({ t: 'pw', op: 'bw-email' }); break;
    case 'cancel': pw.provider = null; send({ t: 'pw', op: 'bw-cancel' }); break;
    case 'unlock':
      if (!pass.value) return;
      send({ t: 'pw', op: 'bw-unlock', password: pass.value });
      pass.value = '';
      break;
    case 'hello': send({ t: 'pw', op: 'bw-unlock' }); break;
    case 'sync': send({ t: 'pw', op: 'bw-sync' }); break;
    case 'lock': send({ t: 'pw', op: 'bw-lock' }); break;
    case 'signout': pw.connect = false; send({ t: 'pw', op: 'bw-signout' }); break;
  }
});

$('#bw').addEventListener('keydown', (e) => {
  if (e.key !== 'Enter' || e.target.tagName !== 'INPUT') return;
  e.preventDefault();
  $('#bw .btn.accent[data-bw]')?.click();
});


let toastTimer = 0;
function toast(text, actions = [], ms = 3000) {
  const box = $('#toasts');
  box.textContent = '';
  const el = document.createElement('div');
  el.className = 'toast';
  el.append(text);
  for (const a of actions) {
    const b = document.createElement('button');
    b.textContent = a.label;
    if (a.primary) b.className = 'primary';
    b.onclick = () => { dismiss(el); a.run(); };
    el.append(b);
  }
  box.append(el);
  clearTimeout(toastTimer);
  if (ms) toastTimer = setTimeout(() => dismiss(el), ms);
}

function dismiss(el) {
  el.classList.add('out');
  setTimeout(() => el.remove(), 160);
}


document.addEventListener('pointerdown', (e) => {
  if (e.button !== 0) return;
  const edge = e.target.closest('.edge');
  if (edge) {
    e.preventDefault();
    return send({ t: 'win', op: 'resize', edge: edge.dataset.edge });
  }
  if (e.target.closest('button, input, #omni, .tab, .pin, .overlay')) return;
  if (e.target.closest('.drag, #tabs-area, #foot')) {
    if (e.detail === 2) return send({ t: 'win', op: 'max' });
    send({ t: 'win', op: 'drag' });
  }
});

for (const b of $$('[data-win]')) b.addEventListener('click', () => send({ t: 'win', op: b.dataset.win }));

$('#back').onclick = () => send({ t: 'cmd', name: 'back' });
$('#fwd').onclick = () => send({ t: 'cmd', name: 'forward' });
$('#reload').onclick = () => send({ t: 'cmd', name: state.nav && state.nav.loading ? 'stop' : 'reload' });
$('#fold').onclick = () => send({ t: 'cmd', name: 'fold' });
$('#newtab').onclick = () => send({ t: 'cmd', name: 'new' });
$('#settings-btn').onclick = () => send({ t: 'cmd', name: 'settings' });
$('#private-btn').onclick = () => send({ t: 'cmd', name: 'private' });
$('#layout-btn').onclick = () => send({ t: 'cmd', name: 'layout' });
$('#update-pill').onclick = () => send({ t: 'update', op: 'restart' });
$('#shield').onclick = (e) => { e.stopPropagation(); send({ t: 'pause' }); };
$('#omni').addEventListener('click', () => send({ t: 'cmd', name: 'edit' }));
$('#omni').addEventListener('keydown', (e) => { if (e.key === 'Enter') send({ t: 'cmd', name: 'edit' }); });


$('#settings').addEventListener('click', (e) => {
  const seg = e.target.closest('.seg button');
  if (seg) {
    const parent = seg.parentElement;
    if (parent.dataset.act === 'layout') {
      if (seg.dataset.v !== state.settings.layout) send({ t: 'cmd', name: 'layout' });
      return;
    }
    const key = parent.dataset.set;
    const num = Number(seg.dataset.v);
    const value = Number.isNaN(num) ? seg.dataset.v : num;
    state.settings[key] = value;
    renderSettings();
    send({ t: 'set', key, value });
    return;
  }
  const tg = e.target.closest('.toggle');
  if (tg) {
    const key = tg.dataset.set;
    state.settings[key] = !state.settings[key];
    renderSettings();
    send({ t: 'set', key, value: state.settings[key] });
    return;
  }
  const un = e.target.closest('[data-unpause]');
  if (un) return send({ t: 'set', key: 'unpause', value: un.dataset.unpause });
  const nv = e.target.closest('[data-unnever]');
  if (nv) return send({ t: 'set', key: 'unnever', value: nv.dataset.unnever });
  if (e.target.closest('[data-close]')) return closeOverlay();
});

$('#check-updates').onclick = () => send({ t: 'update', op: state.app.updateReady ? 'restart' : 'check' });
$('#install-btn').onclick = () => send({ t: 'install' });
$('#default-btn').onclick = () => send({ t: 'default' });
$('#clear-history').onclick = () => send({ t: 'clearHistory' });
$('#repo-btn').onclick = () => { closeOverlay(); send({ t: 'open', url: state.app.repo }); };
$('#open-passwords').onclick = () => send({ t: 'cmd', name: 'passwords' });
$('#pw-btn').onclick = () => send({ t: 'cmd', name: 'passwords' });
for (const b of $$('[data-offer]')) b.addEventListener('click', () => send({ t: 'pw', op: 'offer', act: b.dataset.offer }));

document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && overlay) { e.preventDefault(); closeOverlay(); }
});


if (host) {
  host.addEventListener('message', (e) => {
    const m = e.data;
    switch (m.t) {
      case 'state':
        state = m;
        render();
        break;
      case 'open':
        hostOpened(m.what, m.snap);
        break;
      case 'morph':
        morph(m);
        break;
      case 'thawed':
        if (!overlay) requestAnimationFrame(hideSnap);
        break;
      case 'complete':
        if (m.seq === completeSeq) { hist = m.items; if (overlay === 'cmd') updateCmd(); }
        break;
      case 'recent':
        hist = m.items;
        if (overlay === 'cmd') updateCmd();
        break;
      case 'scroll': {
        const el = nodes.get(m.id);
        const read = el && $('.read', el);
        if (read) read.style.transform = `scaleX(${m.r})`;
        const t = state.tabs.find((t) => t.id === m.id);
        if (t) t.scroll = m.r;
        break;
      }
      case 'toast':
        toast(m.text, [], Math.max(3000, m.text.length * 45));
        break;
      case 'pw':
        onPw(m);
        break;
      case 'smoke':
        if (m.type && overlay === 'cmd') {
          $('#cmd-input').value = m.type;
          $('#cmd-input').dispatchEvent(new Event('input'));
        }
        if (m.close) closeOverlay();
        break;
    }
  });
}

addEventListener('resize', () => requestAnimationFrame(reportLayout));

applyMode();
render();
requestAnimationFrame(() => {
  app.classList.remove('booting');
  send({ t: 'ready' });
  reportLayout();
});
