// Runs in every page before its own scripts. Offers saved accounts on login
// fields and tells Void about submitted sign-ins so it can offer to save them.
// Nothing is filled until the person picks an account.
(() => {
  if (window.top !== window || !window.chrome || !chrome.webview) return;
  const KEY = '__KEY__';
  const wv = chrome.webview;
  const post = wv.postMessage.bind(wv);
  const listen = wv.addEventListener.bind(wv);
  const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value');
  const read = (el) => desc.get.call(el) || '';
  const write = (el, v) => desc.set.call(el, v);

  // Page scripts run after this one and can replace any built-in. Everything
  // the picker and the messages to Void rely on is taken now, so a page
  // cannot hook it later to read the key, reach the picker or fake a click.
  const own = Object.getOwnPropertyDescriptor;
  const bare = (f) => Function.prototype.call.bind(f);
  const blank = Object.create.bind(Object, null);
  const names = Object.keys;
  const now = Date.now;
  const on = bare(EventTarget.prototype.addEventListener);
  const make = bare(Document.prototype.createElement);
  const add = bare(Node.prototype.appendChild);
  const empty = bare(Element.prototype.replaceChildren);
  const attr = bare(Element.prototype.setAttribute);
  const setText = bare(own(Node.prototype, 'textContent').set);
  const parent = bare(own(Node.prototype, 'parentNode').get);
  const docRoot = bare(own(Document.prototype, 'documentElement').get);
  const all = bare(Document.prototype.querySelectorAll);
  const count = bare(own(NodeList.prototype, 'length').get);
  const nth = bare(NodeList.prototype.item);
  const hit = bare(Document.prototype.elementFromPoint);
  const evTarget = bare(own(Event.prototype, 'target').get);
  const prevent = bare(Event.prototype.preventDefault);
  const clientX = bare(own(MouseEvent.prototype, 'clientX').get);
  const clientY = bare(own(MouseEvent.prototype, 'clientY').get);
  const detail = bare(own(UIEvent.prototype, 'detail').get);
  const styles = getComputedStyle.bind(window);
  const css = bare(CSSStyleDeclaration.prototype.getPropertyValue);
  const raise = bare(HTMLElement.prototype.showPopover);
  const lower = bare(HTMLElement.prototype.hidePopover);
  const CHOICE = Symbol('choice');

  // Null prototype, so nothing a page adds to Object.prototype (a toJSON,
  // say) sees the message while it is serialized.
  function send(fields) {
    const m = blank();
    m.t = 'vault';
    m.k = KEY;
    const keys = names(fields);
    for (let i = 0; i < keys.length; i++) m[keys[i]] = fields[keys[i]];
    post(m);
  }

  const isInput = (el) => el instanceof HTMLInputElement;
  const isPass = (el) => isInput(el) && el.type === 'password';
  const hint = /user|login|email|mail|account|identifier|phone/i;
  const isUser = (el) => isInput(el) && /^(text|email|tel)?$/.test(el.type) &&
    (el.type === 'email' || el.autocomplete === 'username' ||
      hint.test([el.name, el.id, el.autocomplete, el.placeholder, el.getAttribute('aria-label')].join(' ')));

  function visible(el) {
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && getComputedStyle(el).visibility !== 'hidden';
  }

  const scope = (el) => (el && el.form) || document;
  const passwords = (root) => [...root.querySelectorAll('input[type=password]')].filter(visible);

  function userFor(pass) {
    const inputs = [...scope(pass).querySelectorAll('input')];
    for (let i = inputs.indexOf(pass) - 1; i >= 0; i--) {
      if (isUser(inputs[i]) && visible(inputs[i])) return inputs[i];
    }
    // Two-step sign-in pages often keep the account in a hidden field.
    return inputs.find((el) => el.autocomplete === 'username' || (el.type === 'email' && read(el))) || null;
  }

  function loginField(el) {
    if (isPass(el)) return el.autocomplete !== 'new-password';
    if (!isUser(el)) return false;
    return el.autocomplete === 'username' || passwords(scope(el)).length > 0 || el.type === 'email';
  }

  let target = null;
  let items = [];
  let locked = false;
  let open = false;
  let shown = 0;
  let layer = [];

  // Built before the page runs. The picker sits in the top layer, above
  // anything the page draws, in a closed shadow root the page cannot reach.
  const host = make(document, 'void-accounts');
  attr(host, 'popover', 'manual');
  attr(host, 'style', 'all:initial;position:fixed;inset:auto;margin:0;z-index:2147483647;display:none');
  const hostStyle = host.style;
  const root = host.attachShadow({ mode: 'closed' });
  root.innerHTML = `<style>
      .m{min-width:220px;max-width:360px;padding:5px;border-radius:10px;background:#10121a;color:#e6e9f2;
        font:13px/1.3 "Segoe UI Variable Text","Segoe UI",system-ui,sans-serif;
        box-shadow:0 0 0 1px #232838,0 14px 40px rgba(0,0,0,.5),0 0 24px rgba(0,224,255,.08);
        animation:in .14s cubic-bezier(.16,1,.3,1)}
      @keyframes in{from{opacity:0;transform:translateY(-4px)}}
      button{all:unset;box-sizing:border-box;display:flex;align-items:center;gap:10px;width:100%;
        height:36px;padding:0 10px;border-radius:7px;cursor:default}
      button:hover,button:focus-visible{background:#161924;box-shadow:inset 2px 0 0 #00e0ff}
      .u{flex:1;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .s{font:11px "Cascadia Mono",Consolas,monospace;color:#5b6377}
      .k{width:16px;height:16px;flex:none;border-radius:50%;
        background:conic-gradient(from 200deg,#00e0ff,#8b5cf6,#00e0ff);
        -webkit-mask:radial-gradient(circle,transparent 4px,#000 4.6px)}
      .x{color:#8b93a7}
      hr{border:0;height:1px;margin:4px 6px;background:#232838}
    </style><div class="m"></div>`;
  const menu = root.querySelector('.m');
  on(menu, 'mousedown', (e) => prevent(e));
  on(menu, 'click', pick);

  function topLayer() {
    const out = [];
    try {
      const list = all(document, ':popover-open, :modal, :fullscreen');
      for (let i = 0, n = count(list); i < n; i++) out[i] = nth(list, i);
    } catch (err) {
      // Older engines without these selectors have nothing to compare.
    }
    return out;
  }

  const plain = (v) => v === '' || v === 'none' || v === 'normal';

  // A click counts only if the person could see what they clicked: the picker
  // has been up for a moment, nothing has made it see-through, and nothing
  // has been put in the top layer over it since it opened.
  function seen(e) {
    if (!e.isTrusted || !open || now() - shown < 400) return false;
    const s = styles(host);
    if (css(s, 'opacity') !== '1' || css(s, 'visibility') !== 'visible') return false;
    if (!plain(css(s, 'filter')) || !plain(css(s, 'clip-path')) ||
      !plain(css(s, 'mix-blend-mode')) || !plain(css(s, 'mask-image'))) return false;
    const over = topLayer();
    for (let i = 0; i < over.length; i++) {
      let known = over[i] === host;
      for (let j = 0; !known && j < layer.length; j++) known = over[i] === layer[j];
      if (!known) return false;
    }
    // Enter or Space on a focused row has no pointer position.
    if (detail(e) === 0) return true;
    return hit(document, clientX(e), clientY(e)) === host;
  }

  function pick(e) {
    if (!seen(e)) return;
    let el = evTarget(e);
    while (el && el !== menu && !el[CHOICE]) el = parent(el);
    if (!el || el === menu) return;
    const c = el[CHOICE];
    hide();
    send(c.key ? { op: 'fill', key: c.key } : { op: c.op });
  }

  function node(tag, cls, text) {
    const el = make(document, tag);
    if (cls) attr(el, 'class', cls);
    if (text) setText(el, text);
    return el;
  }

  function row(key, u, s) {
    const b = node('button');
    b[CHOICE] = { key };
    add(b, node('span', 'k'));
    add(b, node('span', 'u', u || '(no username)'));
    add(b, node('span', 's', s));
    return b;
  }

  function extra(op, label) {
    const b = node('button', 'x', label);
    b[CHOICE] = { op };
    return b;
  }

  function show() {
    if (!target || (!items.length && !locked)) return hide();
    empty(menu);
    for (let i = 0; i < items.length; i++) {
      const it = items[i];
      add(menu, row(`${it.key}`, `${it.u || ''}`, `${it.s || ''}`));
    }
    if (locked) add(menu, extra('unlock', 'Unlock Bitwarden'));
    add(menu, node('hr'));
    add(menu, extra('manage', 'Manage passwords'));
    const r = target.getBoundingClientRect();
    const below = r.bottom + 4 + 200 < innerHeight;
    hostStyle.left = `${Math.max(4, Math.min(r.left, innerWidth - 364))}px`;
    hostStyle.top = below ? `${r.bottom + 4}px` : '';
    hostStyle.bottom = below ? '' : `${innerHeight - r.top + 4}px`;
    if (!open || parent(host) !== docRoot(document)) {
      add(docRoot(document), host);
      hostStyle.display = 'block';
      try {
        raise(host);
      } catch (err) {
        // Already showing.
      }
      layer = topLayer();
      shown = now();
      open = true;
    }
  }

  function hide() {
    if (!open) return;
    open = false;
    hostStyle.display = 'none';
    try {
      lower(host);
    } catch (err) {
      // Already hidden, or taken out of the page.
    }
  }

  function put(el, v) {
    el.focus();
    write(el, v);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  }

  function fill(u, p) {
    const at = target || document.activeElement;
    const pass = isPass(at) ? at : passwords(scope(at))[0];
    const user = pass ? userFor(pass) : isUser(at) ? at : null;
    if (user && u && user.type !== 'hidden') put(user, u);
    if (pass && p) put(pass, p);
    hide();
  }

  document.addEventListener('focusin', (e) => {
    if (!e.isTrusted || !loginField(e.target)) return;
    target = e.target;
    send({ op: 'query' });
  }, true);
  document.addEventListener('mousedown', (e) => {
    if (e.isTrusted && e.target === target && document.activeElement === target) show();
  }, true);
  document.addEventListener('focusout', (e) => {
    if (e.target === target) setTimeout(() => { if (document.activeElement !== target) hide(); }, 0);
  }, true);
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') hide();
    if (e.key === 'Enter' && isPass(e.target)) capture(scope(e.target));
  }, true);
  document.addEventListener('input', (e) => { if (e.target === target) hide(); }, true);
  addEventListener('scroll', hide, true);
  addEventListener('resize', hide);

  listen('message', (e) => {
    const m = e.data;
    if (!m || typeof m !== 'object') return;
    if (m.t === 'vault-list') {
      items = Array.isArray(m.items) ? m.items : [];
      locked = !!m.locked;
      if (target && document.activeElement === target) show();
    } else if (m.t === 'vault-fill') {
      fill(String(m.u || ''), String(m.p || ''));
    }
  });

  let sent = '';
  function capture(root) {
    const fields = passwords(root).filter((p) => read(p));
    if (!fields.length) return;
    let pass = fields[fields.length - 1];
    // On a change-password form the new password is the one typed twice.
    for (let i = 0; i < fields.length; i++) {
      for (let j = i + 1; j < fields.length; j++) {
        if (read(fields[i]) === read(fields[j])) pass = fields[i];
      }
    }
    const user = userFor(pass);
    const u = user ? read(user).trim() : '';
    const p = read(pass);
    if (u + '\n' + p === sent) return;
    sent = u + '\n' + p;
    send({ op: 'submit', u, p });
    // A sign-in that works usually takes the password field away.
    let n = 0;
    const timer = setInterval(() => {
      if (!pass.isConnected || !visible(pass)) {
        clearInterval(timer);
        send({ op: 'submit', u, p, gone: true });
      } else if (++n > 25) {
        clearInterval(timer);
      }
    }, 400);
  }

  document.addEventListener('submit', (e) => capture(e.target), true);
  document.addEventListener('click', (e) => {
    const b = e.target.closest && e.target.closest('button, input[type=submit], input[type=image], [role=button]');
    if (!b) return;
    const root = b.form || b.closest('form') || document;
    if (passwords(root).length) capture(root);
  }, true);
})();
