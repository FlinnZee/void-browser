// Shield's part in the page, registered per navigation before the document
// exists. Runs the page's scriptlets, hides ad elements (site rules and the
// generic rules for classes and ids Void reports back), and applies
// procedural rules such as :has-text() and :remove().
(() => {
  const D = __DATA__;
  // The script is replaced on every navigation, but a frame from another
  // host, or a page that loaded before the swap, must not get these rules.
  if (location.hostname !== D.host) return;

  if (D.scriptlets) {
    try {
      (function () {
        // uBlock's scriptlets read this; Void sets none of its options.
        const scriptletGlobals = {};
        __SCRIPTLETS__
      })();
    } catch (e) {}
  }

  // Taken now, before page scripts can replace them.
  const doc = document;
  const own = Object.getOwnPropertyDescriptor;
  const bare = (f) => Function.prototype.call.bind(f);
  const qsa = bare(Element.prototype.querySelectorAll);
  const dqsa = bare(Document.prototype.querySelectorAll);
  const matches = bare(Element.prototype.matches);
  const closest = bare(Element.prototype.closest);
  const getAttr = bare(Element.prototype.getAttribute);
  const rmAttr = bare(Element.prototype.removeAttribute);
  const attrNames = bare(Element.prototype.getAttributeNames);
  const remove = bare(Element.prototype.remove);
  const text = bare(own(Node.prototype, 'textContent').get);
  const parentEl = bare(own(Node.prototype, 'parentElement').get);
  const nextEl = bare(own(Element.prototype, 'nextElementSibling').get);
  const classList = bare(own(Element.prototype, 'classList').get);
  const styleOf = bare(own(HTMLElement.prototype, 'style').get);
  const setProp = bare(CSSStyleDeclaration.prototype.setProperty);
  const getProp = bare(CSSStyleDeclaration.prototype.getPropertyValue);
  const computed = getComputedStyle.bind(window);
  const insertRule = bare(CSSStyleSheet.prototype.insertRule);
  const sheets = own(Document.prototype, 'adoptedStyleSheets');
  const getSheets = bare(sheets.get);
  const setSheets = bare(sheets.set);
  const MO = MutationObserver;
  const later = setTimeout.bind(window);
  const isTop = window.top === window;

  // One constructed sheet holds every hiding rule. Each rule goes in on its
  // own so one bad selector cannot take the others down, and a rule can
  // never carry more than its selector and the hiding declaration.
  const sheet = new CSSStyleSheet();
  const added = new Set();
  const hide = (sels, decl = 'display:none!important') => {
    for (const s of sels) {
      const key = s + '\u0000' + decl;
      if (added.has(key)) continue;
      added.add(key);
      try {
        insertRule(sheet, `${s}{${decl}}`, sheet.cssRules.length);
      } catch (e) {}
    }
  };
  const attach = () => {
    try {
      const cur = getSheets(doc);
      if (!cur.includes(sheet)) setSheets(doc, [...cur, sheet]);
    } catch (e) {}
  };
  hide(D.hide);
  attach();

  // Procedural rules: each is a chain of operators narrowing a node set,
  // then an action (hide by default).
  const procs = [];
  for (const json of D.proc) {
    try {
      procs.push(JSON.parse(json));
    } catch (e) {}
  }
  const toRegex = (arg) => {
    const m = /^\/(.+)\/([a-z]*)$/s.exec(arg);
    if (m) {
      try {
        return new RegExp(m[1], m[2]);
      } catch (e) {
        return null;
      }
    }
    return null;
  };
  const test = (arg, value) => {
    const re = toRegex(arg);
    return re ? re.test(value) : value.includes(arg);
  };
  const exact = (arg, value) => {
    const re = toRegex(arg);
    return re ? re.test(value) : value === arg;
  };
  const unquote = (s) => s.trim().replace(/^"(.*)"$/s, '$1');
  const OPS = {
    'has-text': (nodes, arg) => nodes.filter((n) => test(arg, text(n) || '')),
    'min-text-length': (nodes, arg) => nodes.filter((n) => (text(n) || '').length >= +arg),
    'matches-path': (nodes, arg) => (test(arg, location.pathname + location.search) ? nodes : []),
    'matches-attr': (nodes, arg) => {
      const i = arg.indexOf('=');
      const name = unquote(i < 0 ? arg : arg.slice(0, i));
      const value = i < 0 ? null : unquote(arg.slice(i + 1));
      return nodes.filter((n) =>
        attrNames(n).some((a) => exact(name, a) && (value === null || exact(value, getAttr(n, a) || ''))),
      );
    },
    'matches-css': (nodes, arg, pseudo = null) => {
      const i = arg.indexOf(':');
      if (i < 0) return [];
      const prop = arg.slice(0, i).trim();
      const want = arg.slice(i + 1).trim();
      return nodes.filter((n) => exact(want, getProp(computed(n, pseudo), prop)));
    },
    'matches-css-before': (nodes, arg) => OPS['matches-css'](nodes, arg, '::before'),
    'matches-css-after': (nodes, arg) => OPS['matches-css'](nodes, arg, '::after'),
    upward: (nodes, arg) => {
      const out = new Set();
      const n = Number(arg);
      for (const node of nodes) {
        let p = null;
        if (Number.isInteger(n) && n > 0) {
          p = node;
          for (let i = 0; i < n && p; i++) p = parentEl(p);
        } else {
          const up = parentEl(node);
          p = up ? closest(up, arg) : null;
        }
        if (p) out.add(p);
      }
      return [...out];
    },
    xpath: (nodes, arg) => {
      const out = new Set();
      for (const ctx of nodes) {
        const r = doc.evaluate(arg, ctx, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null);
        for (let i = 0; i < r.snapshotLength; i++) {
          const n = r.snapshotItem(i);
          if (n instanceof Element) out.add(n);
        }
      }
      return [...out];
    },
    'css-selector': (nodes, arg) => {
      const s = arg.trim();
      const c = s[0];
      if (c === '>' || /^\s/.test(arg)) {
        const out = new Set();
        for (const n of nodes) for (const m of qsa(n, `:scope ${s}`)) out.add(m);
        return [...out];
      }
      if (c === '+' || c === '~') {
        const rest = s.slice(1).trim();
        const out = new Set();
        for (const n of nodes) {
          for (let m = nextEl(n); m; m = c === '~' ? nextEl(m) : null) {
            if (matches(m, rest)) out.add(m);
          }
        }
        return [...out];
      }
      return nodes.filter((n) => matches(n, s));
    },
  };
  const select = (ops) => {
    let nodes = null;
    for (const op of ops) {
      if (nodes === null) {
        if (op.type === 'css-selector') {
          nodes = [...dqsa(doc, op.arg)];
          continue;
        }
        if (op.type === 'xpath') {
          nodes = OPS.xpath([doc], op.arg);
          continue;
        }
        nodes = doc.documentElement ? [...dqsa(doc, '*')] : [];
      }
      const f = OPS[op.type];
      if (!f) return [];
      nodes = f(nodes, op.arg);
      if (!nodes.length) return nodes;
    }
    return nodes || [];
  };
  // Splits `a: b; c: url("x;y")` on the semicolons outside quotes and
  // parentheses.
  const splitDecls = (s) => {
    const out = [];
    let depth = 0;
    let quote = '';
    let start = 0;
    for (let i = 0; i < s.length; i++) {
      const c = s[i];
      if (quote) {
        if (c === '\\') i++;
        else if (c === quote) quote = '';
      } else if (c === '"' || c === "'") quote = c;
      else if (c === '(') depth++;
      else if (c === ')') depth = Math.max(0, depth - 1);
      else if (c === ';' && depth === 0) {
        out.push(s.slice(start, i));
        start = i + 1;
      }
    }
    out.push(s.slice(start));
    return out;
  };
  const styled = (n, decls) => {
    const st = styleOf(n);
    if (!st) return;
    for (const d of splitDecls(decls)) {
      const i = d.indexOf(':');
      if (i > 0) setProp(st, d.slice(0, i).trim(), d.slice(i + 1).replace(/!important/g, '').trim(), 'important');
    }
  };
  const act = (n, a) => {
    if (!a) return styled(n, 'display:none');
    switch (a.type) {
      case 'remove':
        return remove(n);
      case 'style':
        return styled(n, a.arg);
      case 'remove-attr':
        for (const name of a.arg.split('|')) rmAttr(n, name.trim());
        return;
      case 'remove-class':
        for (const c of a.arg.split('|')) classList(n).remove(c.trim());
        return;
    }
  };
  const forceImportant = (decls) =>
    splitDecls(decls)
      .filter((d) => d.includes(':'))
      .map((d) => `${d.replace(/!important/gi, '').trim()} !important`)
      .join(';');
  const runProcs = () => {
    for (const p of procs) {
      try {
        // A plain selector with a style action is just a stylesheet rule.
        if (p.selector.length === 1 && p.selector[0].type === 'css-selector' && p.action?.type === 'style') {
          hide([p.selector[0].arg], forceImportant(p.action.arg));
          continue;
        }
        for (const n of select(p.selector)) act(n, p.action);
      } catch (e) {}
    }
  };

  // Generic hiding: report each class and id once; Void answers with the
  // generic rules that apply to them. Only the top frame can hear answers.
  const generic = D.generic && isTop && window.chrome && chrome.webview;
  const post = generic ? chrome.webview.postMessage.bind(chrome.webview) : null;
  const seenC = new Set();
  const seenI = new Set();
  let newC = [];
  let newI = [];
  const collect = (el) => {
    if (!(el instanceof Element)) return;
    const id = getAttr(el, 'id');
    if (id && !seenI.has(id)) {
      seenI.add(id);
      newI.push(id);
    }
    const cls = getAttr(el, 'class');
    if (cls) {
      for (const c of cls.split(/\s+/)) {
        if (c && !seenC.has(c)) {
          seenC.add(c);
          newC.push(c);
        }
      }
    }
  };
  const report = () => {
    if (!post || (!newC.length && !newI.length)) return;
    // The host reads at most 4000 of each per message, so send in chunks.
    for (let k = 0; k < Math.max(newC.length, newI.length); k += 4000) {
      post({ t: 'shield', c: newC.slice(k, k + 4000), i: newI.slice(k, k + 4000) });
    }
    newC = [];
    newI = [];
  };
  if (generic) {
    chrome.webview.addEventListener('message', (e) => {
      const m = e.data;
      if (m && m.t === 'shield-css' && Array.isArray(m.sel)) hide(m.sel);
    });
  }

  // Work is batched: mutations only queue nodes, and one pass at most every
  // 150 ms reads them.
  let queue = [];
  let timer = 0;
  const pass = () => {
    timer = 0;
    attach();
    if (generic) {
      const q = queue;
      queue = [];
      for (const n of q) {
        if (!(n instanceof Element)) continue;
        collect(n);
        for (const el of qsa(n, '[id],[class]')) collect(el);
      }
      report();
    } else {
      queue = [];
    }
    if (procs.length) runProcs();
  };
  const schedule = () => {
    if (!timer) timer = later(pass, 150);
  };
  const start = () => {
    if (doc.documentElement) queue.push(doc.documentElement);
    pass();
    new MO((records) => {
      for (const r of records) {
        if (r.type === 'attributes') queue.push(r.target);
        else for (const n of r.addedNodes) queue.push(n);
      }
      schedule();
    }).observe(doc, { childList: true, subtree: true, attributes: true, attributeFilter: ['class', 'id'] });
  };
  if (doc.readyState === 'loading') {
    doc.addEventListener('DOMContentLoaded', start, { once: true });
    // Ads above the fold should not wait for the whole document.
    later(() => {
      if (doc.readyState === 'loading' && doc.documentElement) {
        queue.push(doc.documentElement);
        pass();
      }
    }, 50);
  } else {
    start();
  }
})();
