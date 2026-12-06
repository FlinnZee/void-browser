'use strict';

const REPO = 'FlinnZee/void-browser';
const API = 'https://api.github.com/repos/' + REPO;
const CACHE_MS = 10 * 60 * 1000;
const still = matchMedia('(prefers-reduced-motion: reduce)').matches;

const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];
const setAll = (sel, text) => $$(sel).forEach(el => { el.textContent = text; });

// The unauthenticated API allows 60 requests an hour per address, so
// results are kept for a few minutes across page loads.
async function cached(url) {
  const key = 'gh:' + url;
  try {
    const hit = JSON.parse(sessionStorage.getItem(key));
    if (hit && Date.now() - hit.at < CACHE_MS) return hit.data;
  } catch { /* private mode or bad entry: fetch again */ }
  const res = await fetch(url, { headers: { Accept: 'application/vnd.github+json' } });
  if (!res.ok) throw new Error(url + ': ' + res.status);
  const data = await res.json();
  try { sessionStorage.setItem(key, JSON.stringify({ at: Date.now(), data })); } catch { /* full */ }
  return data;
}

function compact(n) {
  if (n < 1000) return String(n);
  if (n < 10000) return (n / 1000).toFixed(1).replace(/\.0$/, '') + 'k';
  return Math.round(n / 1000) + 'k';
}

function countUp(el, to) {
  if (still || to < 10) { el.textContent = compact(to); return; }
  const start = performance.now();
  const dur = 1100;
  const tick = now => {
    const t = Math.min(1, (now - start) / dur);
    const eased = 1 - Math.pow(1 - t, 3);
    el.textContent = compact(Math.round(to * eased));
    if (t < 1) requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
}

async function loadRepo() {
  try {
    const repo = await cached(API);
    $$('[data-stars]').forEach(el => countUp(el, repo.stargazers_count));
    $$('[data-forks]').forEach(el => countUp(el, repo.forks_count));
    if (repo.description) setAll('[data-desc]', repo.description);
  } catch (e) {
    console.warn(e);
  }
}

async function loadRelease() {
  try {
    const rel = await cached(API + '/releases/latest');
    const exe = (rel.assets || []).find(a => a.name === 'void.exe');
    const version = rel.tag_name.replace(/^v/, '');
    setAll('[data-version]', 'v' + version);
    setAll('[data-version-plain]', version);
    setAll('[data-date]', new Date(rel.published_at).toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' }));
    const downloads = (rel.assets || []).reduce((sum, a) => sum + (a.name === 'void.exe' ? a.download_count : 0), 0);
    setAll('[data-downloads]', compact(downloads));
    if (exe) {
      setAll('[data-size]', (exe.size / 1048576).toFixed(1) + ' MB');
      $$('[data-download]').forEach(a => { a.href = exe.browser_download_url; });
    }
    const sums = (rel.assets || []).find(a => a.name === 'SHA256SUMS');
    if (sums) $$('[data-sums]').forEach(a => { a.href = sums.browser_download_url; });
  } catch (e) {
    setAll('[data-version]', 'Free and open source');
    console.warn(e);
  }
}

function platformNote() {
  const ua = navigator.userAgentData?.platform || navigator.platform || '';
  if (!/win/i.test(ua)) $$('[data-platform]').forEach(el => { el.hidden = false; });
}

function layouts() {
  const shots = $$('[data-shots] img');
  const buttons = $$('[data-pick]');
  const thumb = $('.switch .thumb');
  if (!shots.length || !thumb) return;
  let index = 0;
  let timer = 0;
  let visible = false;
  let picked = false;

  const place = btn => {
    thumb.style.width = btn.offsetWidth + 'px';
    thumb.style.transform = `translateX(${btn.offsetLeft}px)`;
  };

  const show = i => {
    index = (i + buttons.length) % buttons.length;
    const name = buttons[index].dataset.pick;
    buttons.forEach((b, j) => b.setAttribute('aria-selected', String(j === index)));
    shots.forEach(img => img.classList.toggle('on', img.dataset.layout === name));
    place(buttons[index]);
  };

  // Cycles on its own while in view, until the visitor picks one.
  const schedule = () => {
    clearInterval(timer);
    if (still || picked || !visible) return;
    timer = setInterval(() => show(index + 1), 4200);
  };

  buttons.forEach((b, i) => b.addEventListener('click', () => {
    picked = true;
    show(i);
    schedule();
  }));

  new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting;
    schedule();
  }).observe($('.window'));

  addEventListener('resize', () => place(buttons[index]));
  document.fonts?.ready.then(() => place(buttons[index]));
  show(0);
}

function tilt() {
  const win = $('[data-tilt]');
  if (!win || still || matchMedia('(pointer: coarse)').matches) return;
  const stage = win.parentElement;
  let raf = 0;
  stage.addEventListener('pointermove', e => {
    cancelAnimationFrame(raf);
    raf = requestAnimationFrame(() => {
      const r = win.getBoundingClientRect();
      const x = (e.clientX - r.left) / r.width;
      const y = (e.clientY - r.top) / r.height;
      win.style.setProperty('--ry', ((x - .5) * 6).toFixed(2) + 'deg');
      win.style.setProperty('--rx', ((.5 - y) * 4 + 2).toFixed(2) + 'deg');
      win.style.setProperty('--mx', (x * 100).toFixed(1) + '%');
      win.style.setProperty('--my', (y * 100).toFixed(1) + '%');
    });
  });
  stage.addEventListener('pointerleave', () => {
    win.style.setProperty('--rx', '2deg');
    win.style.setProperty('--ry', '0deg');
  });
  // Flatten as the window scrolls into view so it reads straight on.
  const flatten = () => {
    if (win.matches(':hover')) return;
    const r = win.getBoundingClientRect();
    const t = Math.max(0, Math.min(1, (innerHeight - r.top) / (innerHeight * .9)));
    win.style.setProperty('--rx', (8 - t * 6).toFixed(2) + 'deg');
  };
  addEventListener('scroll', flatten, { passive: true });
  flatten();
}

function glowCards() {
  $$('.card').forEach(card => card.addEventListener('pointermove', e => {
    const r = card.getBoundingClientRect();
    card.style.setProperty('--mx', (e.clientX - r.left) + 'px');
    card.style.setProperty('--my', (e.clientY - r.top) + 'px');
  }));
}

function reveal() {
  const items = $$('.reveal');
  if (still || !('IntersectionObserver' in window)) {
    items.forEach(el => el.classList.add('in'));
    return;
  }
  $$('.cards .card').forEach((card, i) => card.style.setProperty('--d', (i % 4) * 0.07 + 's'));
  const io = new IntersectionObserver(entries => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      entry.target.classList.add('in');
      io.unobserve(entry.target);
    }
  }, { rootMargin: '0px 0px -8% 0px', threshold: 0.08 });
  items.forEach(el => io.observe(el));
}

function navShadow() {
  const nav = $('.nav');
  const update = () => nav.classList.toggle('scrolled', scrollY > 8);
  addEventListener('scroll', update, { passive: true });
  update();
}

platformNote();
layouts();
tilt();
glowCards();
reveal();
navShadow();
loadRepo();
loadRelease();
