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
  let host = null;
  let menu = null;

  function build() {
    host = document.createElement('void-accounts');
    host.setAttribute('style', 'all:initial;position:fixed;z-index:2147483647;display:none');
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
    menu = root.querySelector('.m');
    menu.addEventListener('mousedown', (e) => e.preventDefault());
    menu.addEventListener('click', (e) => {
      if (!e.isTrusted) return;
      const b = e.target.closest('button');
      if (!b) return;
      if (b.dataset.key) post({ t: 'vault', k: KEY, op: 'fill', key: b.dataset.key });
      else if (b.dataset.op) post({ t: 'vault', k: KEY, op: b.dataset.op });
      hide();
    });
    document.documentElement.appendChild(host);
  }

  function show() {
    if (!target || (!items.length && !locked)) return hide();
    if (!host || !host.isConnected) build();
    const row = (key, u, s) => {
      const b = document.createElement('button');
      b.dataset.key = key;
      b.innerHTML = '<span class="k"></span><span class="u"></span><span class="s"></span>';
      b.children[1].textContent = u || '(no username)';
      b.children[2].textContent = s;
      return b;
    };
    const extra = (op, label) => {
      const b = document.createElement('button');
      b.dataset.op = op;
      b.className = 'x';
      b.textContent = label;
      return b;
    };
    menu.replaceChildren(...items.map((i) => row(i.key, i.u, i.s)));
    if (locked) menu.append(extra('unlock', 'Unlock Bitwarden'));
    menu.append(document.createElement('hr'), extra('manage', 'Manage passwords'));
    const r = target.getBoundingClientRect();
    const below = r.bottom + 4 + 200 < innerHeight;
    host.style.left = `${Math.max(4, Math.min(r.left, innerWidth - 364))}px`;
    host.style.top = below ? `${r.bottom + 4}px` : '';
    host.style.bottom = below ? '' : `${innerHeight - r.top + 4}px`;
    host.style.display = 'block';
  }

  function hide() {
    if (host) host.style.display = 'none';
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
    post({ t: 'vault', k: KEY, op: 'query' });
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
    post({ t: 'vault', k: KEY, op: 'submit', u, p });
    // A sign-in that works usually takes the password field away.
    let n = 0;
    const timer = setInterval(() => {
      if (!pass.isConnected || !visible(pass)) {
        clearInterval(timer);
        post({ t: 'vault', k: KEY, op: 'submit', u, p, gone: true });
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
