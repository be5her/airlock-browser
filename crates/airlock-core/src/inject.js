// Runs in an isolated world of every frame: it shares the DOM with the page but
// none of its JavaScript, so a page cannot patch or observe it.
// Evaluated as `(source)(tag)`, where `tag` is a random prefix that makes this
// document's refs impossible for a page to guess; installs `globalThis.__airlock`.
(tagOfDoc) => {
  if (globalThis.__airlock) return globalThis.__airlock.doc;

  // Named form controls shadow a form's own properties (<input name=action>), in
  // this world too. Forms are therefore only touched through prototype methods.
  const getter = (proto, key) => {
    const g = Object.getOwnPropertyDescriptor(proto, key).get;
    return (o) => g.call(o);
  };
  const childNodesOf = getter(Node.prototype, 'childNodes');
  const nextOf = getter(Node.prototype, 'nextSibling');
  const parentNodeOf = getter(Node.prototype, 'parentNode');
  const isConnectedOf = getter(Node.prototype, 'isConnected');
  const elementsOf = getter(HTMLFormElement.prototype, 'elements');
  const attr = (el, name) => Element.prototype.getAttribute.call(el, name);
  const rectOf = (el) => Element.prototype.getBoundingClientRect.call(el);
  const isForm = (n) => n instanceof HTMLFormElement;

  const ids = new WeakMap();
  const els = new Map();
  let next = 1;
  const idOf = (el) => {
    let n = ids.get(el);
    if (!n) {
      n = next++;
      ids.set(el, n);
      els.set(n, new WeakRef(el));
    }
    return n;
  };
  // Forget elements the page has discarded, once there are enough to matter.
  let sweepAt = 5000;
  const sweep = () => {
    if (els.size < sweepAt) return;
    for (const [n, w] of els) if (!w.deref()?.isConnected) els.delete(n);
    sweepAt = Math.max(5000, els.size * 2);
  };
  const resolve = (n) => {
    const el = els.get(n)?.deref();
    return el && isConnectedOf(el) ? el : null;
  };

  // "Show password" toggles flip the type to text; remember what was a password.
  // The watcher started before the page's first script did.
  const seenPassword = globalThis.__airlockPasswords || new WeakSet();
  const notePasswords = (root) => { for (const el of root.querySelectorAll('input[type=password]')) seenPassword.add(el); };
  notePasswords(document);

  let lastMutation = document.readyState === 'loading' ? performance.now() : -1e9;
  new MutationObserver(() => { lastMutation = performance.now(); })
    .observe(document, { subtree: true, childList: true, attributes: true, characterData: true });

  // Pages with a database wait for it without the thread knowing.
  let stores = false;
  const findStores = () => globalThis.indexedDB?.databases?.().then((d) => { stores = d.length > 0; }, () => {});
  findStores();

  const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'LINK', 'META', 'HEAD', 'TITLE', 'BR', 'WBR', 'SOURCE', 'TRACK', 'PARAM', 'DATALIST', 'OBJECT', 'EMBED']);
  const ROLES = new Set(['button', 'link', 'textbox', 'searchbox', 'combobox', 'checkbox', 'radio', 'switch', 'tab', 'menuitem', 'menuitemcheckbox', 'menuitemradio', 'option', 'slider', 'spinbutton', 'treeitem', 'gridcell']);
  const LANDMARK = { NAV: 'navigation', MAIN: 'main', ASIDE: 'complementary', DIALOG: 'dialog', FORM: 'form' };
  const INTERACTIVE = 'a[href],button,input:not([type=hidden]),select,textarea,summary,[contenteditable]:not([contenteditable=false]),[onclick],iframe,' + [...ROLES].map((r) => `[role=${r}]`).join();
  const LANDMARK_ROLES = new Set(['navigation', 'main', 'complementary', 'dialog', 'alertdialog', 'form', 'search', 'alert', 'status']);

  // Page text must stay on one line and must not be able to imitate an element
  // token, even when split across text nodes.
  const bare = (s) => s.replace(/[\p{Cf}\u034f\u115f\u1160\u3164\ufdd0\ufdd1]+/gu, '').replace(/\s+/g, ' ');
  const clean = (s) => bare(s)
    .replace(/\[(?=\s*[a-z]{0,4}\d*\s*$|\s*[a-z]{3,4}\d)/g, '\\[').replace(/<(?=\/?page)/gi, '&lt;');
  // Nor may a whole line imitate our structural markers.
  const MARKERS = { '=': '\uff1d', '-': '\u2013', '#': '\uff03', '(': '\uff08', '<': '\uff1c' };
  const defang = (t) => t.replace(/^(?:==|---|#|\(iframe|<\/?page)/i, (m) => MARKERS[m[0]] + m.slice(1));
  // What is a secret is known only outside of the page, and half a one is not recognized there.
  // So wherever a text is cut, the next `spare` characters go along between two marks, which no
  // text of the page has. `Secrets` takes them off again, and with them the first half of a
  // secret that the cut goes through.
  let spare = 0;
  const keep = (n) => {
    if (n !== spare) { spare = n; shortUrls = new Map(); }
    return globalThis.__airlock;
  };
  // Not between the two halves of one character.
  const between = (s, i) => (i > 0 && (s.charCodeAt(i) & 0xfc00) === 0xdc00 ? i - 1 : i);
  const following = (s, at) => (spare && at < s.length ? `\ufdd0${s.slice(at, between(s, at + spare + 1))}\ufdd1` : '');
  const clip = (s, n) => {
    if (s.length <= n) return s;
    const at = between(s, n - 1);
    return s.slice(0, at) + following(s, at) + '\u2026';
  };
  const quote = (s, n = 100) => JSON.stringify(clip(clean(s).trim(), n));

  const SECRET_AC = /(^|\s)(current-password|new-password|one-time-code|cc-number|cc-csc|cc-exp(-month|-year)?)(\s|$)/i;
  const SECRET_NAME = /passw|passcode|passphrase|\bpin\b|\botp\b|one.?time|verification.?code|cvv|cvc|secret|card.?number|security.?code|api.?key|token|\bssn\b/i;
  const isSecret = (el) => {
    const tag = el.tagName;
    if (tag !== 'INPUT' && tag !== 'TEXTAREA') return false;
    if (el.type === 'password' || seenPassword.has(el)) return true;
    if (SECRET_AC.test(el.autocomplete || '')) return true;
    const mask = getComputedStyle(el).webkitTextSecurity;
    if (mask && mask !== 'none') return true;
    return SECRET_NAME.test(`${el.name} ${el.id} ${el.placeholder || ''} ${nameOf(el)}`);
  };

  // How much of a label is looked at, at least. All callers but one shorten it to less.
  let most = 400;
  const labelText = (el, without) => {
    let out = '';
    let full = false;
    const enough = most + spare + 1;
    let check = enough;
    const visit = (n) => {
      if (full) return;
      // Never within a word, which could be half a secret. Secrets of several words need all of
      // `spare` behind the place where the label is cut, not counting what `clean` takes out.
      if (out.length > check && /\s/.test(out.at(-1))) {
        out = bare(out);
        full = out.length > enough;
        if (full) return;
        // Not again for each of many empty elements.
        check = Math.max(enough, out.length + enough / 4);
      }
      if (n.nodeType === 3) { out += n.data; return; }
      if (n.nodeType !== 1 || SKIP.has(n.tagName) || without && n.matches(without)) return;
      if (n.tagName === 'SELECT' || n.tagName === 'TEXTAREA') return;
      const al = n.getAttribute('aria-label');
      if (al) { out += ' ' + al + ' '; return; }
      if (n.tagName === 'IMG') { out += ' ' + (n.alt || '') + ' '; return; }
      if (n.tagName === 'svg' || n.tagName === 'SVG') { out += ' ' + (n.querySelector('title')?.textContent || '') + ' '; return; }
      if (n.tagName === 'INPUT') { if (/^(button|submit|reset)$/.test(n.type)) out += ' ' + n.value + ' '; return; }
      if (n.checkVisibility && !n.checkVisibility()) return;
      const slotted = n.tagName === 'SLOT' ? n.assignedNodes() : [];
      for (const c of slotted.length ? slotted : childNodesOf(n.shadowRoot || n)) visit(c);
      out += ' ';
    };
    for (const c of childNodesOf(el.shadowRoot || el)) visit(c);
    return clean(out).trim();
  };

  const nameOf = (el) => {
    const by = el.getAttribute('aria-labelledby');
    if (by) {
      const root = el.getRootNode();
      const t = by.split(/\s+/).map((id) => root.getElementById?.(id)).filter(Boolean)
        .map((n) => n.getAttribute('aria-label') || labelText(n)).join(' ').trim();
      if (t) return t;
    }
    const al = el.getAttribute('aria-label');
    if (al && al.trim()) return al;
    const tag = el.tagName;
    if (tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA') {
      if (tag === 'INPUT' && /^(submit|button|reset)$/.test(el.type)) return el.value || el.title || el.type;
      if (tag === 'INPUT' && el.type === 'image') return el.alt || el.title || 'submit';
      const ls = el.labels;
      if (ls && ls.length) {
        const t = [...ls].map(labelText).join(' ').trim();
        if (t) return t;
      }
      return el.placeholder || el.title || el.getAttribute('aria-placeholder') || el.name || '';
    }
    return labelText(el) || el.title || el.getAttribute('aria-placeholder') || el.getAttribute('data-placeholder') || '';
  };

  const roleOf = (el) => {
    const r = (el.getAttribute('role') || '').trim().split(/\s+/)[0].toLowerCase();
    if (ROLES.has(r)) return r;
    switch (el.tagName) {
      case 'A': return el.hasAttribute('href') ? 'link' : '';
      case 'BUTTON': return 'button';
      case 'SUMMARY': return 'disclosure';
      case 'SELECT': return 'select';
      case 'TEXTAREA': return 'textbox';
      case 'INPUT': switch (el.type) {
        case 'hidden': return '';
        case 'button': case 'submit': case 'reset': case 'image': return 'button';
        case 'checkbox': return 'checkbox';
        case 'radio': return 'radio';
        case 'range': return 'slider';
        case 'file': return 'file';
        case 'text': return 'textbox';
        default: return el.type;
      }
    }
    if (el.isContentEditable && !el.parentElement?.isContentEditable) return 'textbox';
    return '';
  };

  // What lists that pages build themselves consist of.
  const OPTIONS = '[role=option],[role=treeitem],[role=menuitem],[role=menuitemradio]';
  const LISTS = '[role=listbox],[role=tree],[role=menu]';
  const NESTED = `${OPTIONS},[role=group]`;
  // An item of a tree can hold those below it.
  const holdsOptions = (el) => el.matches(OPTIONS) && !!el.querySelector(OPTIONS);
  const ownName = (el) => clean(holdsOptions(el) && !el.hasAttribute('aria-label') && !el.hasAttribute('aria-labelledby')
    ? labelText(el, NESTED) || el.title : nameOf(el)).trim();

  const isDisabled = (el) => el.matches(':disabled') || el.getAttribute('aria-disabled') === 'true' || !!el.closest('[inert]');

  // Query strings and fragments routinely carry tokens, so only their presence
  // is reported.
  // Pages repeat their links, and are read again and again.
  let shortUrls = new Map();
  let shortBase = '';
  const shortUrl = (href) => {
    if (shortBase !== document.baseURI || shortUrls.size > 5000) {
      shortBase = document.baseURI;
      shortUrls = new Map();
    }
    let short = shortUrls.get(href);
    if (short === undefined) shortUrls.set(href, short = shortenUrl(href));
    return short;
  };
  const shortenUrl = (href) => {
    try {
      const u = new URL(href, document.baseURI);
      if (u.protocol === 'javascript:') return '';
      if (u.protocol !== 'http:' && u.protocol !== 'https:') return u.protocol;
      const path = (u.origin === location.origin ? '' : u.host) + u.pathname.replace(/[[\]\s]/g, encodeURIComponent);
      const rest = u.search + u.hash;
      if (path.length + (rest ? 1 : 0) > 90) return clip(path + rest, 90);
      // A secret can reach from the query into the hash, and the end of one is not recognized.
      if (u.search && spare) return `${path}${following(rest, 0)}?\u2026`;
      const p = path + (u.search ? '?\u2026' : '');
      // What is left out here is cut off like anything else: secrets can have such characters.
      const end = u.hash.search(/[=&?[\]\s]/);
      const room = Math.max(1, Math.min(24, 90 - path.length - (u.search ? 2 : 0)));
      return p + (end >= 0 && end <= room ? u.hash.slice(0, end) + following(u.hash, end) : clip(u.hash, room));
    } catch { return ''; }
  };

  const token = (el, role, name) => {
    let s = `[${tagOfDoc}${idOf(el)} ${role}`;
    if (name) s += ' ' + quote(name);
    const tag = el.tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA') {
      if (el.type === 'password') seenPassword.add(el);
      if (el.type === 'checkbox' || el.type === 'radio') {
        s += el.indeterminate ? ' mixed' : el.checked ? ' checked' : ' unchecked';
      } else if (el.type === 'file') {
        if (el.files.length) s += ` files=${el.files.length}`;
      } else if (role !== 'button') {
        if (el.value) s += isSecret(el) ? ' value=(hidden, filled)' : ' value=' + quote(el.value, 120);
        else if (el.placeholder && name !== el.placeholder) s += ' placeholder=' + quote(el.placeholder, 60);
      }
    } else if (tag === 'SELECT') {
      const sel = [...el.selectedOptions].map((o) => clean(o.label).trim());
      s += ' value=' + quote(sel.join(', '));
      const opts = [...el.options].filter((o) => !o.disabled);
      s += ` options(${opts.length})=` + opts.slice(0, 12).map((o) => quote(o.label, 40)).join('|') + (opts.length > 12 ? '|\u2026' : '');
    } else if (role === 'textbox' && el.isContentEditable) {
      const t = clean(el.innerText).trim();
      if (t) s += ' value=' + quote(t, 200);
    }
    if (role === 'link' && tag === 'A') { const u = shortUrl(el.href); if (u) s += ' ' + u; }
    const a = (k) => el.getAttribute('aria-' + k);
    if (tag !== 'INPUT' && a('checked')) s += a('checked') === 'true' ? ' checked' : ' unchecked';
    if (a('selected') === 'true') s += ' selected';
    if (a('pressed') === 'true') s += ' pressed';
    if (a('expanded')) s += a('expanded') === 'true' ? ' expanded' : ' collapsed';
    if (a('current') && a('current') !== 'false') s += ' current';
    if (tag === 'SUMMARY') s += el.parentElement?.open ? ' expanded' : ' collapsed';
    if (isDisabled(el)) s += ' disabled';
    if (el.required) s += ' required';
    if (el.readOnly) s += ' readonly';
    if (a('invalid') === 'true' || (el.matches?.(':user-invalid'))) {
      s += ' invalid';
      if (el.validationMessage) s += '=' + quote(el.validationMessage, 80);
    }
    return s + ']';
  };

  const NODE_BUDGET = 60000;

  const deepActive = () => {
    let a = document.activeElement;
    while (a?.shadowRoot?.activeElement) a = a.shadowRoot.activeElement;
    return a && a !== document.body && a !== document.documentElement ? a : null;
  };

  const SAFE_CLIP = /^(none|auto|)$/;
  // Styles that hide content from people but not from a DOM walk: a favourite
  // spot for injected instructions.
  // Every style that is looked up costs, so nothing is that has no effect on the element.
  const REPLACED = /^(img|svg|iframe|frame|canvas|video|audio|object|embed)$/i;
  const concealed = (el, cs, display, native) => {
    if (native) return false;
    if (parseFloat(cs.opacity) < 0.05) return true;
    if (!el.childElementCount && parseFloat(cs.fontSize) < 1) return true;
    if (cs.clipPath.startsWith('inset(') && /inset\((100|[5-9]\d)%/.test(cs.clipPath)) return true;
    // Not the box of a picture or a frame, which can be scaled and cut like any other.
    const inline = display === 'inline' && !REPLACED.test(el.tagName);
    if (!inline) {
      const transform = cs.transform;
      if (transform !== 'none' && /^matrix\(0, 0, 0, 0,/.test(transform)) return true;
      if (parseFloat(cs.textIndent) < -200) return true;
    }
    if (el.parentElement?.tagName === 'DETAILS' && !el.checkVisibility()) return true;
    const position = cs.position;
    const positioned = position !== 'static';
    const clips = !inline && (cs.overflow !== 'visible' || (position === 'absolute' || position === 'fixed') && !SAFE_CLIP.test(cs.clip));
    if (!positioned && !clips) return false;
    const r = rectOf(el);
    if (clips && r.width <= 1 && r.height <= 1) return true;
    if (clips && (r.width < 1 || r.height < 1)) return true;
    return positioned && (r.right + scrollX < -200 || r.bottom + scrollY < -200 || r.left + scrollX > innerWidth * 4);
  };

  // `found` gets every element that has a ref in the text, with its role.
  const snap = (found) => {
    sweep();
    const active = deepActive();
    const lines = [];
    let buf = '';
    let budget = NODE_BUDGET;
    let truncated = false;
    let focused = null;
    // Where in `buf` the text begins that follows the last element token.
    let loose = 0;
    const put = (s) => { buf += s; loose = buf.length; };
    const flush = (prefix = '') => {
      const t = buf.replace(/ {2,}/g, ' ').trim();
      buf = '';
      loose = 0;
      if (t) lines.push(prefix + defang(t));
    };

    const walkChildren = (el, st) => {
      const root = el.shadowRoot;
      if (root) { for (const c of root.childNodes) walk(c, st); return; }
      if (el.tagName === 'SLOT') {
        const a = el.assignedNodes();
        if (a.length) { for (const c of a) walk(c, st); return; }
      }
      const shut = el.tagName === 'DETAILS' && !el.open;
      for (let c = el.firstChild; c; c = nextOf(c)) if (!shut || c.nodeType === 1) walk(c, st);
    };

    // st: { vis(): text here is visible, ptr: an ancestor already is a pointer target }
    const walk = (node, st) => {
      if (budget-- <= 0) {
        // The text it ends in may be half a secret, and what follows is not known. So the cut is
        // made before that.
        if (!truncated && spare) {
          const text = buf.slice(loose).replace(/ {2,}/g, ' ');
          const at = between(text, Math.max(0, text.length - spare));
          buf = buf.slice(0, loose) + (at ? text.slice(0, at) + following(text, at) + '\u2026' : '');
        }
        truncated = true;
        return;
      }
      if (isForm(node)) {
        const cs = getComputedStyle(node);
        const display = cs.display;
        if (display === 'none' || concealed(node, cs, display, false)) return;
        flush();
        const name = attr(node, 'aria-label');
        lines.push(`== form${name ? ' ' + quote(name, 60) : ''} ==`);
        for (const c of childNodesOf(node)) walk(c, { vis: () => cs.visibility === 'visible', ptr: st.ptr });
        flush();
        return;
      }
      if (node.nodeType === 3) {
        if (node.data.trim() && st.vis()) buf += clean(node.data);
        else if (buf && !buf.endsWith(' ')) buf += ' ';
        return;
      }
      if (node.nodeType !== 1) return;
      const el = node;
      const tag = el.tagName;
      if (SKIP.has(tag)) { if (tag === 'BR') flush(); return; }
      const cs = getComputedStyle(el);
      const display = cs.display;
      if (display === 'none') return;
      // Text painted in no colour at all is not there for people.
      let painted;
      const vis = () => painted ??= cs.visibility === 'visible' && !(/^rgba\(.*, 0\)$/.test(cs.color) && cs.backgroundClip !== 'text');

      let role = roleOf(el);
      const native = tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA';
      if (concealed(el, cs, display, native)) return;
      if (!role && tag !== 'IFRAME' && el !== document.body && el !== document.documentElement) {
        const clickable = !st.ptr && cs.cursor === 'pointer' || el.hasAttribute('onclick')
          // Focusable on purpose and holding nothing else to click: a custom control.
          || el.getAttribute('tabindex') === '0' && !el.querySelector(INTERACTIVE);
        if (clickable && vis()) role = 'clickable';
      }

      const block = !(display.startsWith('inline') || display === 'contents' || display === 'table-cell');
      if (display === 'table-cell' && buf.trim() && !buf.endsWith('| ')) buf += ' | ';

      const h = /^H([1-6])$/.exec(tag) || (el.getAttribute('role') === 'heading' ? [0, el.getAttribute('aria-level') || '2'] : null);
      const lmRole = (el.getAttribute('role') || '').toLowerCase();
      const lm = LANDMARK_ROLES.has(lmRole) ? lmRole : LANDMARK[tag];
      if (lm && vis()) {
        flush();
        const n = el.getAttribute('aria-label') || '';
        lines.push(`== ${lm}${n ? ' ' + quote(n, 60) : ''} ==`);
      } else if (block) flush();

      if (el === active) focused = el;

      if (role && vis()) {
        const name = nameOf(el);
        const r = el.getBoundingClientRect();
        const sized = r.width > 0 && r.height > 0;
        // Collapse a control into one token only when that loses nothing.
        const leaf = native || role === 'textbox' || (name.length <= 100 && !el.querySelector(INTERACTIVE) &&
          !(el.shadowRoot || el).querySelector('h1,h2,h3,h4,p,li,table'));
        if (sized || native || tag === 'A') {
          if (!leaf || name || role !== 'clickable') found?.push([el, role]);
          if (!leaf) {
            put(' ' + token(el, role, el.getAttribute('aria-label') || '') + ' ');
            walkChildren(el, { vis, ptr: true });
          } else if (name || role !== 'clickable') put(' ' + token(el, role, name) + ' ');
          else walkChildren(el, { vis, ptr: true });
        } else walkChildren(el, { vis, ptr: true });
      } else if (tag === 'IMG') {
        if (el.alt && vis()) put(` (img ${quote(el.alt, 80)}) `);
      } else if (tag === 'svg' || tag === 'SVG') {
        const t = el.getAttribute('aria-label') || el.querySelector('title')?.textContent;
        if (t && vis()) put(` (img ${quote(t, 80)}) `);
      } else if (tag === 'CANVAS' || tag === 'VIDEO' || tag === 'AUDIO') {
        put(` [${tagOfDoc}${idOf(el)} ${tag.toLowerCase()}] `);
      } else if (tag === 'IFRAME' || tag === 'FRAME') {
        if (vis()) { flush(); lines.push(`(iframe ${quote(el.title || el.name || '', 60)} ${shortUrl(el.src)})`); }
      } else {
        walkChildren(el, { vis, ptr: st.ptr || role === 'clickable' });
      }

      if (block) {
        flush(h ? '#'.repeat(Math.min(6, +h[1] || 2)) + ' ' : tag === 'LI' ? '- ' : '');
      }
    };

    if (document.body) walk(document.body, { vis: () => true, ptr: false });
    flush();
    // Drop landmark headers that turned out to be empty.
    const out = lines.filter((l, i) => !(l.startsWith('== ') && (i + 1 >= lines.length || lines[i + 1].startsWith('== '))));
    const se = document.scrollingElement || document.documentElement;
    return {
      lines: out,
      title: clip(clean(document.title).trim(), 200),
      url: clip(location.href, 2000),
      focused: focused ? `${tagOfDoc}${idOf(focused)}` : null,
      scroll: se ? { y: Math.round(scrollY), h: se.scrollHeight, vh: innerHeight } : null,
      truncated,
    };
  };

  const seen = (el) => el.checkVisibility({ opacityProperty: true, visibilityProperty: true });

  // The next frame. Frames out of sight get none, so not for long.
  const tick = () => new Promise((r) => {
    const late = setTimeout(() => { cancelAnimationFrame(next); r(); }, 40);
    const next = requestAnimationFrame(() => { clearTimeout(late); r(); });
  });

  const describe = (el) => {
    const role = roleOf(el) || el.tagName.toLowerCase();
    return `${role.slice(0, 30)} ${quote(nameOf(el), 60)}`;
  };

  const deepHit = (x, y) => {
    let el = document.elementFromPoint(x, y);
    while (el && el.shadowRoot) {
      const inner = el.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === el) break;
      el = inner;
    }
    return el;
  };
  const composedContains = (a, b) => {
    for (let n = b; n; n = parentNodeOf(n) || n.host || null) if (n === a) return true;
    return false;
  };

  // What the policy layer needs to know about an element before touching it.
  const PAYFRAMES = ['stripe.com', 'braintree', 'adyen.com', 'checkout.com', 'paypal.com', 'squarecdn.com', 'squareup.com', 'klarna', 'worldpay.com', 'mollie.com']
    .map((h) => `iframe[src*="${h}"]`).join();
  const facts = (el) => {
    // Whatever is inside a button is the button.
    el = el.closest('button') || el;
    const f = el.form instanceof HTMLFormElement ? el.form : el.closest('form');
    const form = isForm(f) ? f : null;
    const submits = !!form && ((el.tagName === 'BUTTON' && el.type === 'submit') || (el.tagName === 'INPUT' && /^(submit|image)$/.test(el.type)));
    let target = null;
    if (form) {
      const own = (k) => (submits ? attr(el, 'form' + k) : null) || attr(form, k);
      let action = document.URL;
      try { action = new URL(own('action') || document.URL, document.baseURI).href; } catch { /* unparsable: submits nowhere */ }
      const controls = [...elementsOf(form)].filter((c) => c.tagName === 'INPUT');
      target = {
        action,
        method: (own('method') || 'get').toLowerCase(),
        hasPassword: controls.some((c) => c.type === 'password' || seenPassword.has(c)),
        hasPayment: controls.some((c) => /\bcc-/.test(attr(c, 'autocomplete') || '') || /card.?number|cvv|cvc/i.test(`${attr(c, 'name')} ${c.id} ${attr(c, 'placeholder')}`)),
        submit: clip(clean(defaultButton(form)).trim(), 200),
        // No address of its own: a script takes it from here.
        scripted: !own('action'),
      };
    }
    const href = el.closest('a[href]')?.href || null;
    return {
      role: roleOf(el) || el.tagName.toLowerCase(),
      // The items below one in a tree are not what a click on it is about.
      name: clip(clean((holdsOptions(el) && ownName(el)) || nameOf(el)).trim(), 200),
      tag: el.tagName.toLowerCase(),
      type: typeof el.type === 'string' ? el.type : '',
      secret: isSecret(el),
      password: el.type === 'password' || seenPassword.has(el) || /(current|new)-password/i.test(attr(el, 'autocomplete') || ''),
      disabled: isDisabled(el),
      submits,
      // Enter here presses the form's default button.
      enters: !!form && (el.tagName === 'SELECT' || (el.tagName === 'INPUT' && !/^(submit|image|button|reset|file)$/.test(el.type))),
      href,
      // The link opens another page, instead of being a button in disguise.
      elsewhere: !!href && /^https?:/.test(href) && href.split('#')[0] !== document.URL.split('#')[0]
        && el.tagName !== 'BUTTON' && !el.closest('a[href]').hasAttribute('onclick'),
      // Card fields often live in a frame of the payment service.
      payframe: !!document.querySelector(PAYFRAMES),
      multiline: el.tagName === 'TEXTAREA' || el.isContentEditable,
      hint: clip(clean(`${attr(el, 'title') || ''} ${attr(el, 'data-testid') || ''} ${attr(el, 'name') || ''} ${attr(el, 'id') || ''} ${attr(el, 'class') || ''}`).trim(), 300),
      form: target,
    };
  };

  const defaultButton = (form) => {
    const b = [...elementsOf(form)].find((c) => (c.tagName === 'BUTTON' && c.type === 'submit') || (c.tagName === 'INPUT' && /^(submit|image)$/.test(c.type)));
    return b ? nameOf(b) || b.value || '' : '';
  };

  // What a sign-in page asks for. Only the top document is asked.
  const loginForm = () => {
    const inputs = [];
    const buttons = [];
    const look = (root) => {
      for (const el of root.querySelectorAll('*')) {
        if (el.tagName === 'INPUT' && !/^(submit|image)$/.test(el.type)) inputs.push(el);
        else if (el.tagName === 'INPUT') buttons.push(el);
        else if (el.tagName === 'BUTTON' || attr(el, 'role') === 'button') buttons.push(el);
        if (el.shadowRoot) look(el.shadowRoot);
      }
    };
    look(document);
    const usable = (el) => {
      const r = rectOf(el);
      return r.width > 4 && r.height > 4 && !isDisabled(el) && !el.readOnly && getComputedStyle(el).visibility === 'visible';
    };
    const auto = (el) => (attr(el, 'autocomplete') || '').toLowerCase();
    const about = (el) => `${attr(el, 'name') || ''} ${el.id} ${attr(el, 'placeholder') || ''} ${nameOf(el)}`;
    const all = inputs.filter(usable);
    const text = all.filter((el) => /^(text|email|tel|number|url|)$/.test(el.type) || el.type === 'password');
    const short = text.filter((el) => el.maxLength === 1);
    const isCode = (el) => auto(el).includes('one-time-code')
      || (/otp|2fa|mfa|two.?factor|one.?time|verification|authenticat|security.?code|passcode|\bcode\b|(رمز|كود) (التحقق|التأكيد|الأمان)/i.test(about(el)) && !/zip|post|promo|coupon|country|area/i.test(about(el))
        && ((el.maxLength > 0 && el.maxLength <= 10) || el.inputMode === 'numeric' || /^(tel|number)$/.test(el.type)));
    const out = (stage, more) => ({ stage, host: location.hostname, ...more });
    const button = (form, field) => {
      const near = buttons.filter((b) => usable(b) && (form ? b.form === form || form.contains(b) : true));
      const b = near.find((b) => b.type === 'submit' && b.form)
        || near.find((b) => /^(log|sign).?(in|on)\b|^(next|continue|submit|verify|confirm|anmelden|weiter|suivant|continuar|siguiente|avanti)\b|^(تسجيل الدخول|سجّ?ل الدخول|(ال)?دخول|التالي|(ال)?متابعة|استمرار|تأكيد|(ال)?تحقق|إرسال)(\s|$)/i.test((nameOf(b) || b.value || '').trim()));
      return b && b !== field ? idOf(b) : 0;
    };
    const passwords = text.filter((el) => el.type === 'password' && !isCode(el) && el.maxLength !== 1);
    if (passwords.length > 1 || passwords.some((el) => auto(el).includes('new-password'))) return out('other');
    if (passwords.length) {
      const p = passwords[0];
      const before = text.filter((el) => el !== p && el.form === p.form && !isCode(el) && (p.compareDocumentPosition(el) & 2));
      const u = before.find((el) => /username|email/.test(auto(el))) || before.at(-1);
      return u ? out('both', { user: idOf(u), password: idOf(p), button: button(p.form, p) })
        : out('password', { password: idOf(p), button: button(p.form, p) });
    }
    const code = short.length >= 6 && short.length <= 8 ? short : text.filter(isCode).slice(0, 1);
    if (code.length) return out('code', { code: code.map(idOf), button: button(code[0].form, code[0]) });
    const page = `${location.pathname} ${text[0]?.form ? attr(text[0].form, 'action') || '' : ''} ${document.title}`;
    const u = text.find((el) => auto(el).includes('username'))
      || (/log.?in|sign.?in|log.?on|auth|sso|session|anmeld|connexion|acceso|تسجيل الدخول/i.test(page)
        && text.find((el) => el.type === 'email' || /user|login|identifier|e-?mail|account.?(name|id)|اسم المستخدم|البريد/i.test(about(el))));
    return u ? out('user', { user: idOf(u), button: button(u.form, u) }) : out('none');
  };

  // Checks the place and fills the field in one go, so that nothing can come between.
  // `kind` is user, password or code.
  const fillLogin = (n, value, kind, place) => {
    const el = resolve(n);
    if (!el || !el.isConnected) return { err: 'the field is gone' };
    if (location.origin !== place.origin) return { err: 'the page is not the one it is for' };
    if (kind === 'password' && el.type !== 'password') return { err: 'the field would show it' };
    if (kind === 'code' && !loginForm().code?.includes(n)) return { err: 'the field is not for a code' };
    if (el.form instanceof HTMLFormElement) {
      // Buttons can send a form elsewhere than the form itself says.
      const senders = [...elementsOf(el.form)].filter((c) => (c.tagName === 'BUTTON' && c.type === 'submit') || (c.tagName === 'INPUT' && /^(submit|image)$/.test(c.type)));
      const ways = [[el.form, 'action', 'target'], ...senders.map((b) => [b, 'formaction', 'formtarget'])];
      for (const [from, action, target] of ways) {
        let to;
        try { to = new URL(attr(from, action) || document.URL, document.baseURI); } catch { return { err: 'the form leads nowhere' }; }
        const ours = place.sites.some((s) => to.hostname === s || to.hostname.endsWith(`.${s}`));
        if (!ours || (to.protocol !== location.protocol && to.protocol !== 'https:')) return { err: 'the form sends it to another site' };
        const where = attr(from, target) || attr(document.querySelector('base[target]') || from, 'target') || '';
        if (!/^(_self|_top|_parent)?$/i.test(where)) return { err: 'the form sends it to another window or frame' };
      }
    }
    if (kind !== 'user') seenPassword.add(el);
    el.focus();
    el.value = value;
    fire(el, 'input');
    fire(el, 'change');
    return el.value === value ? { ok: true } : { err: 'the field did not take it' };
  };
  const pressLogin = (n) => { resolve(n)?.click(); return {}; };

  // Loads the pictures that were left out so far.
  const showImages = () => {
    for (const i of document.images) {
      if (i.complete && !i.naturalWidth && (i.src || i.srcset)) {
        if (attr(i, 'srcset')) i.srcset = i.srcset;
        else i.src = i.src;
      }
    }
  };

  // What the user is shown when asked about a step: the form as it is filled in, or
  // else the surroundings of the element.
  const summary = (n) => {
    const el = n ? resolve(n) : deepActive();
    if (!el) return { fields: [], context: '' };
    const f = el.form instanceof HTMLFormElement ? el.form : el.closest('form');
    const box = (isForm(f) && f) || el.closest('[role=dialog],[role=alertdialog],dialog,tr,[role=row],li,article,fieldset');
    const fields = [];
    if (box) {
      const all = isForm(box) ? [...elementsOf(box), ...box.querySelectorAll('[contenteditable=""],[contenteditable=true]')] : box.querySelectorAll('input,select,textarea,[contenteditable=""],[contenteditable=true]');
      for (const c of all) {
        if (fields.length >= 40) break;
        const tag = c.tagName;
        if (tag === 'BUTTON' || tag === 'FIELDSET' || tag === 'OUTPUT' || tag === 'OBJECT') continue;
        if (tag === 'INPUT' && /^(submit|button|image|reset)$/.test(c.type)) continue;
        if (/^(checkbox|radio)$/.test(c.type) && !c.checked) continue;
        const v = tag === 'SELECT' ? [...c.selectedOptions].map((o) => o.label).join(', ')
          : c.type === 'file' ? [...c.files].map((x) => x.name).join(', ')
            : /^(checkbox|radio)$/.test(c.type) ? 'yes' : c.isContentEditable ? c.innerText : c.value;
        if (!v) continue;
        const hidden = tag === 'INPUT' && c.type === 'hidden';
        const name = clean(nameOf(c)).trim() || attr(c, 'name') || c.id || '';
        // Hidden fields are mostly plumbing, but one can change what happens.
        const text = clean(String(v)).trim();
        const long = hidden && text.length > 60 ? `${clip(text, 61)} (${text.length} characters)` : clip(text, 500);
        fields.push([clip(name, 80) + (hidden ? ' (not shown on the page)' : ''), isSecret(c) ? '(hidden)' : long]);
      }
    }
    return { fields, context: box && box !== f ? clip(clean(box.innerText || '').trim(), 500) : '' };
  };

  // Where an item's own text is, or else its pictures, without those of the items in it.
  // What stands in a button may be the one that unfolds it.
  const ownRects = (el) => {
    const range = document.createRange();
    const collect = (text, besides) => {
      const out = [];
      const visit = (n) => {
        if (text && n.nodeType === 3 && n.data.trim()) { range.selectNodeContents(n); out.push(...range.getClientRects()); }
        if (n.nodeType !== 1 || n.matches(besides)) return;
        if (/^(img|svg)$/i.test(n.tagName)) { if (!text) out.push(rectOf(n)); } else for (const c of childNodesOf(n)) visit(c);
      };
      for (const c of childNodesOf(el)) visit(c);
      return out.filter((r) => r.width > 0 && r.height > 0);
    };
    for (const text of [true, false]) {
      for (const besides of [`${NESTED},button,[role=button]`, NESTED]) {
        const out = collect(text, besides);
        if (out.length) return out;
      }
    }
    // Only a name, or an icon of the stylesheet: what is above the first item in it.
    const all = rectOf(el);
    const inner = [...el.querySelectorAll(NESTED)].map(rectOf).find((r) => r.width > 0 && r.height > 0);
    return [inner && inner.top - all.top > 1 ? new DOMRect(all.x, all.y, all.width, inner.top - all.top) : all];
  };

  const point = async (n) => {
    const el = resolve(n);
    if (!el) return { err: 'STALE_REF' };
    // Moving the page can close a list, so an option is only moved within it if that will do.
    if (el.matches(OPTIONS)) {
      const r = await pointAt(el, 'nearest');
      if (r.err !== 'ELEMENT_OBSCURED' && r.err !== 'ELEMENT_NOT_VISIBLE') return r;
    }
    return pointAt(el, 'center');
  };
  const pointAt = async (el, block) => {
    const f = facts(el);
    if (f.disabled) return { err: 'ELEMENT_DISABLED', facts: f };
    const holds = holdsOptions(el);
    const within = (a, hit) => composedContains(a, hit) && (!holds || hit.closest(OPTIONS) === el);
    let target = el;
    // Custom checkboxes hide the real input and style its label.
    if (el.tagName === 'INPUT' && (el.type === 'checkbox' || el.type === 'radio')) {
      const r = el.getBoundingClientRect();
      const cs = getComputedStyle(el);
      if ((r.width < 2 || r.height < 2 || parseFloat(cs.opacity) < 0.05 || cs.visibility !== 'visible') && el.labels?.length) target = el.labels[0];
    }
    target.scrollIntoView({ block, inline: block, behavior: 'instant' });
    let r;
    let prev = null;
    // Wait for the element to stop moving.
    for (let i = 0; i < 25; i++) {
      await tick();
      if (!target.isConnected) return { err: 'STALE_REF' };
      const rs = (holds ? ownRects(el) : [...target.getClientRects()]).filter((q) => q.width > 0 && q.height > 0);
      r = rs[0] || null;
      if (r && prev && Math.abs(r.x - prev.x) < 1 && Math.abs(r.y - prev.y) < 1 && Math.abs(r.width - prev.width) < 1) break;
      prev = r;
    }
    if (!r) return { err: 'ELEMENT_NOT_VISIBLE', facts: f };
    let obscured = null;
    let sawViewport = false;
    for (const [fx, fy] of [[0.5, 0.5], [0.25, 0.5], [0.75, 0.5], [0.5, 0.2], [0.5, 0.8], [0.1, 0.1]]) {
      const x = r.x + r.width * fx;
      const y = r.y + r.height * fy;
      if (x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) continue;
      sawViewport = true;
      const hit = deepHit(x, y);
      if (!hit) continue;
      if (within(target, hit) || within(el, hit)) return { x, y, facts: f };
      // Clicking anywhere on its label works a control just as well.
      if ([...(el.labels || [])].some((l) => composedContains(l, hit))) return { x, y, facts: f };
      obscured = obscured || hit;
    }
    if (!sawViewport) return { err: 'ELEMENT_NOT_VISIBLE', facts: f };
    return { err: 'ELEMENT_OBSCURED', by: obscured ? describe(obscured) : 'unknown', facts: f };
  };

  // Maps a point inside a child frame to this document, provided the frame is
  // what one would actually hit there.
  const hop = (frame, x, y) => {
    const r = rectOf(frame);
    const cs = getComputedStyle(frame);
    const sx = frame.offsetWidth ? r.width / frame.offsetWidth : 1;
    const sy = frame.offsetHeight ? r.height / frame.offsetHeight : 1;
    const px = r.x + (frame.clientLeft + parseFloat(cs.paddingLeft) + x) * sx;
    const py = r.y + (frame.clientTop + parseFloat(cs.paddingTop) + y) * sy;
    if (px < 0 || py < 0 || px >= innerWidth || py >= innerHeight) return { err: 'ELEMENT_NOT_VISIBLE' };
    const hit = deepHit(px, py);
    if (hit !== frame) return { err: 'ELEMENT_OBSCURED', by: hit ? describe(hit) : 'unknown' };
    return { x: px, y: py };
  };

  // Everything about one element that the page listing shortens.
  const detail = (n) => {
    const el = resolve(n);
    if (!el) return { err: 'STALE_REF' };
    const all = 20000;
    most = all;
    const name = clip(clean(nameOf(el)).trim(), all);
    most = 400;
    return {
      role: roleOf(el) || el.tagName.toLowerCase(),
      name,
      href: el.closest('a[href]')?.href || null,
      title: el.title || null,
      value: typeof el.value !== 'string' || !el.value ? null : isSecret(el) ? '(hidden)' : el.value,
      options: el.tagName === 'SELECT' ? [...el.options].map((o) => clean(o.label).trim()) : null,
      text: clip(clean(el.innerText || '').trim(), all),
    };
  };

  // Screenshots show what fields and text contain, so secrets are masked while one is
  // taken: password fields, and whatever contains the start of a known credential.
  let masked = [];
  const mask = (prefixes) => {
    const least = Math.min(...prefixes.map((p) => p.length));
    const known = prefixes.length ? new RegExp(prefixes.map((p) => p.replace(/[^\w]/g, '\\$&')).join('|')) : null;
    const cover = (el) => {
      masked.push([el, el.style.getPropertyValue('-webkit-text-security'), el.style.getPropertyPriority('-webkit-text-security')]);
      el.style.setProperty('-webkit-text-security', 'disc', 'important');
    };
    const visit = (root) => {
      for (const el of root.querySelectorAll('*')) {
        if (el.shadowRoot) visit(el.shadowRoot);
        if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') {
          if (el.value && (isSecret(el) || known?.test(el.value))) cover(el);
        } else if (known && el.style && el.textContent.length >= least && known.test(el.textContent)) {
          // The innermost element that still contains all of it.
          if (![...el.children].some((c) => known.test(c.textContent))) cover(el);
        }
      }
    };
    visit(document);
    return tick().then(() => masked.length);
  };
  const unmask = () => {
    for (const [el, v, p] of masked) v ? el.style.setProperty('-webkit-text-security', v, p) : el.style.removeProperty('-webkit-text-security');
    masked = [];
  };

  const fire = (el, type) => el.dispatchEvent(new Event(type, { bubbles: true, composed: true }));

  // Focuses a field and selects its content, so the next insertText replaces it.
  const focusField = (n, clear) => {
    const el = resolve(n);
    if (!el) return { err: 'STALE_REF' };
    const f = facts(el);
    if (f.disabled) return { err: 'ELEMENT_DISABLED', facts: f };
    if (el.readOnly) return { err: 'ELEMENT_READONLY', facts: f };
    const input = el.tagName === 'INPUT';
    const editable = el.tagName === 'TEXTAREA' || el.isContentEditable ||
      (input && !/^(checkbox|radio|button|submit|reset|image|file|hidden)$/.test(el.type));
    if (!editable) return { err: 'NOT_EDITABLE', facts: f };
    el.scrollIntoView({ block: 'center', behavior: 'instant' });
    el.focus();
    let needsEnd = false;
    const direct = input && /^(date|time|datetime-local|month|week|color|range)$/.test(el.type);
    if (!direct) {
      if (el.isContentEditable) {
        const range = document.createRange();
        range.selectNodeContents(el);
        if (!clear) range.collapse(false);
        const s = getSelection();
        s.removeAllRanges();
        s.addRange(range);
      } else if (clear) el.select();
      else {
        // Email and number inputs have no selection API; the caller presses End.
        try { el.setSelectionRange(el.value.length, el.value.length); } catch { needsEnd = true; }
      }
    }
    return { ok: true, direct, needsEnd, facts: f, empty: el.isContentEditable ? !el.textContent : !el.value };
  };

  const focusOnly = (n) => {
    const el = resolve(n);
    if (!el) return { err: 'STALE_REF' };
    el.scrollIntoView({ block: 'nearest', behavior: 'instant' });
    el.focus();
    return { ok: true, facts: facts(el) };
  };

  const setValue = (n, v) => {
    const el = resolve(n);
    if (!el) return { err: 'STALE_REF' };
    const old = el.value;
    el.value = v;
    // Browsers normalise (#FF0000 becomes #ff0000); an outright reject leaves the
    // field empty, or a colour input black.
    const refused = el.type === 'color' ? el.value.toLowerCase() !== v.toLowerCase() : v !== '' && !el.value;
    if (refused) el.value = old;
    if (refused) return { err: 'INVALID_VALUE', hint: `${el.type} input rejected the value` };
    fire(el, 'input');
    fire(el, 'change');
    return { ok: true };
  };

  // Reports whether typing took effect without returning the content.
  const checkTyped = (n, v) => {
    const el = resolve(n);
    if (!el) return { ok: true, gone: true };
    const got = el.isContentEditable ? el.innerText : el.value;
    return { ok: true, matches: clean(got).trim() === clean(v).trim(), empty: !got };
  };

  // Which of `all` are called `want`. The way it is written counts only when it tells some
  // of them apart.
  const same = (t) => clean(t).normalize('NFKC').trim().toLowerCase();
  const called = (all, want, namesOf = (o) => [o.name]) => {
    const exact = clean(want).trim();
    const loose = same(want);
    const hits = all.filter((o) => namesOf(o).includes(exact));
    return hits.length ? hits : all.filter((o) => namesOf(o).some((t) => same(t) === loose));
  };
  // The agent sees long names shortened.
  const shortened = (all, want) => {
    const start = /^(.{20,})\u2026$/.exec(same(want))?.[1];
    return start ? all.filter((o) => same(o.name).startsWith(start)) : [];
  };

  const selectOption = (n, wanted, nth) => {
    const el = resolve(n);
    if (!el) return { err: 'STALE_REF' };
    const f = facts(el);
    if (el.tagName !== 'SELECT') return { err: 'NOT_A_SELECT', facts: f };
    if (f.disabled) return { err: 'ELEMENT_DISABLED', facts: f };
    const opts = [...el.options];
    const label = (o) => clean(o.label).trim();
    const off = (o) => o.disabled || !!o.closest('optgroup')?.disabled;
    const picked = [];
    for (const w of wanted) {
      const all = called(opts, w, (o) => [o.value, label(o)]);
      // Some lists have the most used ones a second time at the top.
      const usable = all.filter((o) => !off(o));
      const hits = usable.filter((o, i) => usable.findIndex((x) => x.value === o.value) === i);
      if (!hits.length) return { err: all.length ? 'OPTION_DISABLED' : 'OPTION_NOT_FOUND', facts: f, options: opts.slice(0, 200).map(label) };
      if (hits.length > 1 && !nth || nth > hits.length) {
        const about = (o) => [o.closest('optgroup')?.label, `value ${JSON.stringify(clean(o.value))}`].filter(Boolean).join(', ');
        return { err: 'AMBIGUOUS', facts: f, nth, matches: hits.slice(0, 50).map((o) => ({ name: label(o), role: 'option', near: about(o) })), count: hits.length };
      }
      picked.push(hits[nth ? nth - 1 : 0]);
    }
    if (el.multiple) for (const o of opts) o.selected = picked.includes(o);
    else el.selectedIndex = picked[0].index;
    fire(el, 'input');
    fire(el, 'change');
    return { ok: true };
  };

  // Every element the agent could click that is called `want`. Of one inside another, only
  // the inner one: a click on it is a click on both.
  const withName = (want) => {
    const found = [];
    snap(found);
    const all = found.map(([el, role]) => ({ el, role, name: ownName(el) })).filter((o) => o.name);
    let hits = called(all, want);
    if (!hits.length) hits = shortened(all, want);
    const outer = new Set();
    const mine = new Set(hits.map((o) => o.el));
    for (const { el } of hits) for (let n = parentNodeOf(el) || el.host; n; n = parentNodeOf(n) || n.host) if (mine.has(n)) outer.add(n);
    hits = hits.filter((o) => !outer.has(o.el));
    return { hits, all };
  };
  const refOf = (el) => `${tagOfDoc}${idOf(el)}`;
  // Only so many are told apart in words.
  const TOLD = 50;
  const named = (want) => {
    const { hits, all } = withName(want);
    const part = same(want);
    const close = hits.length ? [] : all.filter((o) => same(o.name).includes(part)).slice(0, 10);
    const tell = (o, i) => ({ ref: refOf(o.el), role: o.role, name: o.name, near: i < TOLD ? around(o.el) : '', disabled: isDisabled(o.el) });
    return { hits: hits.map(tell), close: close.map(tell) };
  };
  // The refs of all that have one of these names.
  const namedAny = (all) => all.flatMap((want) => withName(want).hits.map((o) => refOf(o.el)));
  // What tells an element from others of its name. It is cut only once no secret is in it.
  const around = (el) => {
    const own = ownName(el);
    for (let b = el.parentElement; b; b = b.parentElement) {
      if (!b.matches('tr,[role=row],li,article,fieldset,section,form,dialog,[role=dialog],[role=group],[role=treeitem]')) continue;
      const t = b.matches(OPTIONS) ? ownName(b) : clean(b.getAttribute('aria-label') || labelText(b)).trim();
      if (t && t !== own) return t;
    }
    return '';
  };

  // Dropdowns that the page builds itself: a control that opens a list, which can be anywhere
  // in the document, and hold only what is in view or has been loaded.
  // Element -> what is known about its list.
  const pickers = new WeakMap();
  // Whether something around it is shut or put aside, so that nothing of it shows. `known` has
  // the answers for the others beside it.
  const folded = (el, known) => {
    const from = el.parentElement;
    let pos = getComputedStyle(el).position;
    const key = `${pos === 'absolute' || pos === 'fixed' ? pos : ''}`;
    const had = known.get(from) || {};
    if (key in had) return had[key];
    known.set(from, had);
    had[key] = false;
    for (let b = from; b && b !== document.body; b = b.parentElement) {
      const cs = getComputedStyle(b);
      const r = rectOf(b);
      const placed = cs.position === 'absolute' || cs.position === 'fixed';
      const [x, y] = cs.position === 'fixed' ? [0, 0] : [scrollX, scrollY];
      const aside = placed && (r.right + x < -200 || r.bottom + y < -200);
      // A box cuts off only what is placed within it.
      const holds = pos !== 'fixed' && (pos !== 'absolute' || cs.position !== 'static') || cs.transform !== 'none';
      const shut = holds && (cs.overflowY !== 'visible' && r.height < 2 || cs.overflowX !== 'visible' && r.width < 2);
      if (aside || shut || /^inset\(100%/.test(cs.clipPath)) return had[key] = true;
      if (holds) pos = cs.position;
    }
    return false;
  };
  const shown = (el, known = new Map()) => { const r = rectOf(el); return r.width > 0 && r.height > 0 && seen(el) && !folded(el, known); };
  const allShown = (all) => { const known = new Map(); return all.filter((el) => shown(el, known)); };
  const shownOptions = () => {
    const roots = [document];
    for (const r of roots) for (const el of r.querySelectorAll('*')) if (el.shadowRoot) roots.push(el.shadowRoot);
    return allShown(roots.flatMap((r) => [...r.querySelectorAll(OPTIONS)]));
  };
  const listOf = (o) => { let l = o; for (let p = o; p; p = p.parentElement) if (p.matches(LISTS)) l = p; return l; };
  // The element that says it opens a list: the one given, or one just inside or around it.
  const CONTROL = '[role=combobox],[aria-haspopup],[aria-expanded]';
  const controlOf = (el) => {
    const is = (c) => c.matches(CONTROL) && !c.matches(OPTIONS)
      && (attr(c, 'role') === 'combobox' || c.hasAttribute('aria-expanded') || /^(true|listbox|tree|menu)$/.test(attr(c, 'aria-haspopup')));
    if (el.matches(OPTIONS)) return null;
    if (is(el)) return el;
    const inside = [...el.querySelectorAll(CONTROL)].filter(is);
    const boxes = inside.filter((c) => attr(c, 'role') === 'combobox');
    if (boxes.length === 1 || inside.length === 1) return boxes[0] || inside[0];
    for (let c = el.parentElement, i = 0; c && i < 3; c = c.parentElement, i++) if (is(c)) return c;
    return null;
  };
  // The options of the list that the control names as its own. `sure` if it is one, even if
  // nothing is in it yet.
  const linked = (el, c) => {
    const from = [c, el, ...c.querySelectorAll('[aria-controls],[aria-owns]')];
    const ids = from.flatMap((x) => `${attr(x, 'aria-controls') || ''} ${attr(x, 'aria-owns') || ''}`.split(/\s+/)).filter(Boolean);
    const lists = [...new Set(ids)].map((id) => c.getRootNode().getElementById?.(id) || document.getElementById(id)).filter(Boolean);
    return {
      own: allShown([...new Set(lists.flatMap((l) => [...l.querySelectorAll(OPTIONS)]))]),
      sure: lists.some((l) => l.matches(LISTS) || l.querySelector(LISTS)),
    };
  };
  const spotOf = (o) => { const r = rectOf(o); return `${Math.round(r.left + scrollX)} ${Math.round(r.top + scrollY)} ${ownName(o)}`; };
  // Without such a link, it is the options that were not there before.
  const optionsOf = (el, p) => {
    const { own, sure } = linked(el, p.control);
    if (own.length || sure) return own;
    return shownOptions().filter((o) => {
      if (p.mine.has(o)) return true;
      if (p.before.has(o) || composedContains(o, el)) return false;
      // Pages also build a list anew that was there all the time.
      if (!p.spots.has(spotOf(o))) return true;
      p.before.add(o);
      return false;
    });
  };
  // What the control shows: the values of its fields, and its text without its list and label.
  const says = (el, c) => {
    const inner = composedContains(el, c) ? el : c;
    const values = [inner, ...inner.querySelectorAll('input')].map((x) => (typeof x.value === 'string' && !isSecret(x) ? x.value : ''));
    const labels = (attr(c, 'aria-labelledby') || '').split(/\s+/).filter((id) => id && !composedContains(inner, c.getRootNode().getElementById?.(id)));
    const besides = [LISTS, OPTIONS, 'label', ...labels.map((id) => `#${CSS.escape(id)}`)].join();
    let text = '';
    // Beside a bare field, its value often stands in the element around it.
    for (let b = inner, i = 0; b && !text && i < 4; b = b.parentElement, i++) {
      if (b !== inner && [...b.querySelectorAll(`select,textarea,${CONTROL}`)].some((x) => !composedContains(inner, x) && !composedContains(x, inner))) break;
      text = labelText(b, besides);
    }
    return [...values, text].map((t) => clean(t).trim()).filter(Boolean);
  };
  // Whether `name` is in there as words of their own: "Room 1" is not in "Room 12".
  const mentions = (said, name) => {
    const want = same(name);
    const part = (c) => !!c && /[\p{L}\p{N}\p{M}]/u.test(c);
    return !!want && said.some((t) => {
      const s = same(t);
      for (let i = s.indexOf(want); i >= 0; i = s.indexOf(want, i + 1)) {
        if (!(part(want[0]) && part(s[i - 1])) && !(part(want.at(-1)) && part(s[i + want.length]))) return true;
      }
      return false;
    });
  };

  // Gets ready to choose from the list of an element. Says whether it is open already, which
  // is only so if one can tell that a list is the one of this element and not of another.
  const picker = (n) => {
    const el = resolve(n);
    if (!el) return { err: 'STALE_REF' };
    const f = facts(el);
    const control = controlOf(el);
    if (!control) return { err: 'NOT_A_SELECT', facts: f };
    if (f.disabled || isDisabled(control)) return { err: 'ELEMENT_DISABLED', facts: f };
    const p = { control, before: new WeakSet(), spots: new Set(), mine: new WeakSet(), seen: [], box: null, said: [] };
    let open = linked(el, control).own.length > 0;
    if (!open) {
      const all = shownOptions();
      const old = pickers.get(el);
      if (old && all.some((o) => old.mine.has(o))) {
        // Still open from an earlier step.
        p.before = old.before;
        p.spots = old.spots;
        p.mine = old.mine;
        open = true;
      } else for (const o of all) { p.before.add(o); p.spots.add(spotOf(o)); }
    }
    pickers.set(el, p);
    return { ok: true, open, expanded: attr(control, 'aria-expanded') === 'true' };
  };

  const scrolls = (e) => e.scrollHeight > e.clientHeight + 4 && /(auto|scroll|overlay)/.test(getComputedStyle(e).overflowY);
  const placeOf = (o, box) => {
    const r = rectOf(o);
    if (!box) return [r.left + scrollX, r.top + scrollY];
    const b = rectOf(box);
    return [r.left - b.left + box.scrollLeft, r.top - b.top + box.scrollTop];
  };
  const near = (a, b) => Math.abs(a[0] - b[0]) < 4 && Math.abs(a[1] - b[1]) < 4;

  // Adds the options there are now to those seen before. With `fresh`, starts anew.
  const readOptions = async (n, fresh) => {
    const el = resolve(n);
    const p = el && pickers.get(el);
    if (!p) return { err: 'STALE_REF' };
    let now = optionsOf(el, p);
    // Lists slide in, and places tell apart what looks the same.
    for (let i = 0, last = null; now.length && i < 25; i++) {
      const at = rectOf(now[0]);
      if (last && Math.abs(at.y - last.y) < 1 && Math.abs(at.x - last.x) < 1 && at.height === last.height) break;
      last = at;
      await tick();
      now = optionsOf(el, p);
    }
    if (fresh) { p.seen = []; p.names = new Map(); }
    p.box = null;
    if (now.length) {
      const edge = listOf(now[0]).parentElement?.parentElement;
      for (let b = now[0].parentElement; b && b !== document.body && !composedContains(b, p.control); b = b.parentElement) {
        if (scrolls(b)) { p.box = b; break; }
        if (b === edge) break;
      }
    }
    const top = p.box ? p.box.scrollTop : 0;
    // Lists that draw only what is in view use their elements again, hide or drop them.
    const known = new Map();
    const kept = p.seen.every((s) => s.disabled || s.el.isConnected && shown(s.el, known) && ownName(s.el) === s.name && near(placeOf(s.el, p.box), s.at));
    // They also put them anywhere in the document, so the order is the one that people see.
    const places = new Map(now.map((o) => [o, placeOf(o, p.box)]));
    now.sort((a, b) => Math.round(places.get(a)[1]) - Math.round(places.get(b)[1]));
    let added = 0;
    let before = '';
    for (const o of now) {
      p.mine.add(o);
      const name = ownName(o);
      const at = places.get(o);
      const twins = p.names.get(name) || [];
      const old = twins.find((s) => near(s.at, at)) || twins.find((s) => s.el === o && (s.top === top || Math.abs(s.at[1] - at[1]) < 4));
      if (old) Object.assign(old, { el: o, at, top, disabled: isDisabled(o) });
      else {
        const group = o.parentElement?.closest(NESTED);
        const entry = {
          el: o, name, at, top, disabled: isDisabled(o), role: roleOf(o),
          near: [group && (group.matches(OPTIONS) ? ownName(group) : clean(nameOf(group)).trim()), o.title !== name && clean(o.title).trim(), before && `after ${quote(before, Infinity)}`].filter(Boolean).join(', '),
        };
        p.names.set(name, [...twins, entry]);
        p.seen.push(entry);
        added++;
      }
      before = name;
    }
    const busy = now.some((o) => listOf(o).getAttribute('aria-busy') === 'true');
    return {
      ok: true, kept, added, count: p.seen.length, ready: !busy && now.some((o) => !isDisabled(o)), rolls: !!p.box,
      whole: fresh && whole.has(contentsOf(p)),
      // Lists that load more end with a row that says so.
      tail: now.length > 0 && isDisabled(now.at(-1)),
      many: now.some((o) => listOf(o).getAttribute('aria-multiselectable') === 'true'),
    };
  };

  // Lists that were read to their end, by what is in them. Pages have the same one in many
  // places, and to prove that nothing more comes takes a while.
  const whole = new Set();
  const contentsOf = (p) => (p.seen.length ? `${listOf(p.seen[0].el).className}\n${p.seen.map((s) => s.name).join('\n')}` : '');
  const readWhole = (n) => {
    const el = resolve(n);
    const p = el && pickers.get(el);
    if (whole.size > 50) whole.clear();
    if (p) whole.add(contentsOf(p));
    return {};
  };
  const shownOptionIn = (b) => [...b.querySelectorAll(OPTIONS)].find((o) => shown(o));
  // Moves the list: to its top, its bottom, a page on, or a place.
  const rollOptions = async (n, to) => {
    const el = resolve(n);
    const b = el && pickers.get(el)?.box;
    if (!b) return { moved: false };
    const from = b.scrollTop;
    if (to === 'bottom' && b.scrollHeight - b.clientHeight - from < 2) {
      // The page is told only of a move, and may have been too busy for the last one.
      b.scrollTo({ top: from - 3, behavior: 'instant' });
      await tick();
    }
    const top = to === 'top' ? 0 : to === 'bottom' ? b.scrollHeight : to === 'on' ? from + Math.max(20, b.clientHeight - rectOf(shownOptionIn(b) || b).height, b.clientHeight / 2) : to;
    b.scrollTo({ top, behavior: 'instant' });
    // The page hears of it with the next frame, and mostly draws in that one or the one after.
    await tick();
    await tick();
    return { moved: Math.abs(b.scrollTop - from) >= 1 };
  };

  const optionsCalled = (n, want) => {
    const el = resolve(n);
    const p = el && pickers.get(el);
    if (!p) return { err: 'STALE_REF' };
    let hits = called(p.seen, want);
    if (!hits.length) hits = shortened(p.seen, want);
    return {
      hits: hits.map((s) => ({ i: p.seen.indexOf(s), name: s.name, role: s.role, near: s.near, disabled: s.disabled })),
      options: p.seen.slice(0, 200).map((s) => s.name),
    };
  };

  // The ref of an option that was seen, or where the list has to be for it to be there.
  const optionAt = (n, i) => {
    const el = resolve(n);
    const p = el && pickers.get(el);
    const s = p?.seen[i];
    if (!s) return { err: 'STALE_REF' };
    p.said = says(el, p.control);
    p.wasOn = isOn(s.el);
    const there = s.el.isConnected && shown(s.el) && ownName(s.el) === s.name && near(placeOf(s.el, p.box), s.at);
    return there ? { ref: `${tagOfDoc}${idOf(s.el)}`, on: isOn(s.el) } : { top: s.top };
  };
  const isOn = (o) => attr(o, 'aria-selected') === 'true' || attr(o, 'aria-checked') === 'true';

  // Whether the control took the option that was clicked.
  const tookOption = (n, i) => {
    const el = resolve(n);
    const p = el && pickers.get(el);
    const s = p?.seen[i];
    if (!s) return { gone: true };
    const now = says(el, p.control);
    const changed = now.join('\n') !== p.said.join('\n');
    const mentioned = mentions(now, s.name);
    const closed = !s.el.isConnected || !shown(s.el);
    return {
      // Commands leave no trace in what opened them, nor does what was chosen already.
      silent: s.role === 'menuitem' || closed && (s.role === 'menuitemradio' || p.wasOn),
      // Without a change, a mention may be of something else.
      shows: now.some((t) => same(t) === same(s.name)) || changed && mentioned,
      changed: changed || mentioned,
      on: s.el.isConnected && isOn(s.el),
    };
  };
  // Which of the options chosen before the control no longer shows.
  const missing = (n, names) => {
    const el = resolve(n);
    const c = el && controlOf(el);
    if (!c) return { missing: [] };
    const now = says(el, c);
    return { missing: names.filter((t) => !mentions(now, t)) };
  };

  const checkedState = (n) => {
    const el = resolve(n);
    if (!el) return { err: 'STALE_REF' };
    if (el.tagName === 'INPUT' && (el.type === 'checkbox' || el.type === 'radio')) return { ok: true, checked: el.checked };
    const a = el.getAttribute('aria-checked') || el.getAttribute('aria-pressed');
    if (a) return { ok: true, checked: a === 'true' };
    return { err: 'NOT_CHECKABLE', facts: facts(el) };
  };

  const scrollBy = (n, dir, pages) => {
    let el = n ? resolve(n) : null;
    if (n && !el) return { err: 'STALE_REF' };
    // Scroll the nearest scrollable ancestor, else the biggest scrollable area.
    while (el && !scrolls(el)) el = el.parentElement;
    if (!el) {
      el = document.scrollingElement || document.documentElement;
      if (!n && el.scrollHeight <= el.clientHeight + 4) {
        let best = null; let area = 0;
        for (const e of document.querySelectorAll('div,main,section,ul,article')) {
          if (e.clientHeight > 100 && e.clientWidth * e.clientHeight > area && scrolls(e)) { best = e; area = e.clientWidth * e.clientHeight; }
        }
        if (best) el = best;
      }
    }
    const before = el.scrollTop;
    const page = Math.max(100, el.clientHeight * 0.85);
    if (dir === 'top') el.scrollTo({ top: 0, behavior: 'instant' });
    else if (dir === 'bottom') el.scrollTo({ top: el.scrollHeight, behavior: 'instant' });
    else el.scrollBy({ top: (dir === 'up' ? -1 : 1) * page * pages, behavior: 'instant' });
    return { ok: true, moved: Math.round(el.scrollTop - before), y: Math.round(el.scrollTop), max: Math.round(el.scrollHeight - el.clientHeight) };
  };

  const reveal = (n) => {
    const el = resolve(n);
    if (!el) return { err: 'STALE_REF' };
    el.scrollIntoView({ block: 'center', behavior: 'instant' });
    return { ok: true };
  };

  const hasText = (t) => {
    const want = clean(t).trim().toLowerCase();
    if (clean(document.body?.innerText || '').toLowerCase().includes(want)) return true;
    // innerText stops at shadow roots.
    return snap().lines.join(' ').toLowerCase().includes(want);
  };

  // The same search, answering with every hit and enough of the text before and after it for the
  // caller to tell whether a credential is what matched. Only what is shown is searched. What
  // follows a cut goes along with the text around a hit, in its marks.
  const textAround = (t) => {
    const lower = (s) => [...s].map((c) => { const l = c.toLowerCase(); return l.length === c.length ? l : c; }).join('');
    const want = lower(clean(t).trim());
    const hits = [];
    for (const text of [clean(document.body?.innerText || ''), snap().lines.join(' ')]) {
      let src = '';
      const cuts = [];
      text.split(/[\ufdd0\ufdd1]/).forEach((s, i) => { if (i % 2) cuts.push([src.length, s]); else src += s; });
      const piece = (a, b, last) => {
        let out = '';
        for (const [at, s] of cuts) {
          if (at < a || at > b || at === b && !last) continue;
          out += `${src.slice(a, at)}\ufdd0${s}\ufdd1`;
          a = at;
        }
        return out + src.slice(a, b);
      };
      const low = lower(src);
      for (let i = low.indexOf(want); i >= 0 && hits.length < 100; i = low.indexOf(want, i + 1)) {
        let a = Math.max(0, i - spare);
        let b = Math.min(src.length, i + want.length + spare);
        while (a > 0 && i - a < 20000 && src[a - 1] !== ' ') a--;
        while (b < src.length && b - i < 20000 && src[b] !== ' ') b++;
        const end = i + want.length;
        hits.push([piece(a, i), piece(i, end), piece(end, b, true)]);
        if (!want) break;
      }
    }
    return hits;
  };

  // Scripts that have not run yet. Some never do, so none counts for long.
  const scripts = globalThis.__airlockScripts || new Map();
  const toRun = () => {
    for (const [el, at] of scripts) if (performance.now() - at > 500) scripts.delete(el);
    return scripts.size > 0;
  };

  const quietFor = () => performance.now() - lastMutation;

  // Waits until the page is done, which is when nothing has happened in it for STILL ms and a frame
  // has been drawn since the last change. That is watched for the whole time, every time: whatever
  // says sooner that a page has nothing to do, like an idle callback, does not know of what goes on
  // outside of its thread. False if it goes on and on.
  //
  // It is watched in steps of a MOMENT. One that takes much longer tells that the page was at work
  // and may just have asked for something, so MORE steps have to follow. But some computers save
  // power and let timers wait, the page's as well, so that most take four times as long. So a step
  // is only late if it took twice as long as usual, and counts for STEP ms at most.
  const STILL = 100;
  const MOMENT = 10;
  const STEP = 20;
  const MORE = 5;
  const FRAME = 17;
  // How much longer it may go on if that is because the computer is slow.
  const SLOW = 500;
  // How long an answer about the databases takes at most when nothing is before it.
  const QUICK = 8;
  // A step that took this long was real work. What it asked for may take as long again, and nothing
  // tells of it: a database that is only being made can answer at once that there is none.
  const WORK = 50;
  // How much longer it may go on for slow ones. That is no page that never rests, but one whose
  // data is being written. If no answer comes at all, the next ones are not waited for like that.
  const WRITING = 2000;
  let silent = false;
  const pause = (ms) => new Promise((r) => { setTimeout(r, ms); });
  // The next frame, however long it takes. When it came, says when it was asked for: whatever the
  // page had waiting by then has run. Where one does not come, the next ones are not waited for
  // until one does.
  let undrawn = false;
  const nextFrame = () => new Promise((r) => {
    const asked = performance.now();
    const late = setTimeout(() => { undrawn = true; r(-1e9); }, undrawn ? 40 : SLOW);
    requestAnimationFrame(() => { clearTimeout(late); undrawn = false; r(asked); });
  });
  // How long the last steps took.
  const recent = [MOMENT, MOMENT, MOMENT, MOMENT, MOMENT];
  const rest = async (frame, limit) => {
    const start = performance.now();
    // For how long the page was seen to be still since `change`, and the steps since a late one.
    let [change, still, steps] = [lastMutation, 0, 0];
    const changed = () => {
      if (change === lastMutation) return false;
      [change, still, steps] = [lastMutation, 0, 0];
      return true;
    };
    let lost = 0;
    let writing = 0;
    const within = async (ms, wait) => {
      const from = performance.now();
      const r = await wait;
      const over = performance.now() - from - ms - FRAME;
      if (over > 0) { steps = 0; lost = Math.min(SLOW, lost + over); }
      return r;
    };
    const watch = async () => {
      const usual = [...recent].sort((a, b) => a - b)[2];
      const from = performance.now();
      steps++;
      await within(Math.max(MOMENT, 2 * usual - FRAME), pause(MOMENT));
      const took = performance.now() - from;
      recent.push(took);
      recent.shift();
      if (!changed()) still += Math.min(STEP, took);
      if (took > Math.max(WORK, 3 * usual)) still = -Math.min(SLOW / 2, 2 * took);
    };
    // Whoever keeps the databases answers in turn. While one is being made, the answer has to wait,
    // and still does not tell of it. So there is none only after two quick answers in a row. Where
    // there is one, nothing tells whether the page waits for it. But if the answers are slow, so is
    // what the page wants, and it takes longer to be sure.
    const ask = async () => {
      const had = stores;
      const from = performance.now();
      // Never past the time that whoever waits for us has.
      const left = start + limit + SLOW + WRITING - from;
      const none = pause(Math.max(0, Math.min(limit, left))).then(() => 'none');
      const answer = await Promise.race([findStores(), none]);
      const took = performance.now() - from;
      if (took > QUICK && !silent) writing = Math.min(WRITING, writing + took);
      if (answer === 'none') {
        // Too little time was left to tell anything if it was as quick as that.
        if (took > QUICK) silent = true;
        steps = 0;
        return false;
      }
      silent = false;
      if (stores && !had) still = 0;
      if (stores && took > QUICK) still = Math.min(still, STILL - Math.min(SLOW / 2, 2 * took));
      if (took > (stores ? QUICK : FRAME) || stores && !had) steps = 0;
      return took <= QUICK;
    };
    // An answer is quick, too, when what was before it had just come to its end. The page hears of
    // that after us, and what it does then takes a moment. So the second one comes later.
    const quiet = async () => {
      for (let quick = 0, i = 0; i < 6 && quick < 2; i++) {
        if (quick && stores) await watch();
        quick = await ask() ? quick + 1 : 0;
        if (changed() || !steps) return false;
        if (quick === 2) return true;
      }
      steps = 0;
      return false;
    };
    // Whatever waits for the next frame.
    let drawn = frame ? await within(FRAME, nextFrame()) : 1e9;
    for (;;) {
      changed();
      if (!toRun() && (drawn >= lastMutation || undrawn) && still >= STILL && steps >= MORE && await quiet()) return true;
      if (performance.now() - start - lost - writing > limit) return false;
      // What a frame has changed may go on with the next one.
      if (!toRun() && drawn < lastMutation && !undrawn) drawn = await within(FRAME, nextFrame());
      else await watch();
    }
  };
  const factsOf = (n) => { const el = resolve(n); return el ? { facts: facts(el) } : { err: 'STALE_REF' }; };
  const activeFacts = () => { const a = deepActive(); return { facts: a ? facts(a) : null }; };
  const elementOf = (n) => resolve(n);

  globalThis.__airlock = {
    doc: tagOfDoc, keep, snap, point, focusField, focusOnly, setValue, checkTyped, selectOption, checkedState,
    named, namedAny, picker, readOptions, rollOptions, optionsCalled, optionAt, tookOption, missing, readWhole,
    scrollBy, reveal, hasText, textAround, quietFor, rest, factsOf, summary, showImages, loginForm, fillLogin, pressLogin, activeFacts, elementOf, seen, hop, detail, mask, unmask,
  };
  return tagOfDoc;
}
