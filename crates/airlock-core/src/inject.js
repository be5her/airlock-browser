// Runs in an isolated world of every frame: it shares the DOM with the page but
// none of its JavaScript, so a page cannot patch or observe it.
// Evaluated as `(source)(docOrdinal)`; installs `globalThis.__airlock`.
(docOrdinal) => {
  if (globalThis.__airlock) return globalThis.__airlock.doc;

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
  const resolve = (n) => {
    const el = els.get(n)?.deref();
    return el && el.isConnected ? el : null;
  };

  let lastMutation = performance.now();
  new MutationObserver(() => { lastMutation = performance.now(); })
    .observe(document, { subtree: true, childList: true, attributes: true, characterData: true });

  const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'LINK', 'META', 'HEAD', 'TITLE', 'BR', 'WBR', 'SOURCE', 'TRACK', 'PARAM', 'DATALIST', 'OBJECT', 'EMBED']);
  const ROLES = new Set(['button', 'link', 'textbox', 'searchbox', 'combobox', 'checkbox', 'radio', 'switch', 'tab', 'menuitem', 'menuitemcheckbox', 'menuitemradio', 'option', 'slider', 'spinbutton', 'treeitem', 'gridcell']);
  const LANDMARK = { NAV: 'navigation', MAIN: 'main', ASIDE: 'complementary', DIALOG: 'dialog', FORM: 'form' };
  const LANDMARK_ROLES = new Set(['navigation', 'main', 'complementary', 'dialog', 'alertdialog', 'form', 'search', 'alert', 'status']);

  // Page text must stay on one line and must not be able to imitate an element
  // token, even when split across text nodes.
  const clean = (s) => s.replace(/[\s\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff]+/g, ' ')
    .replace(/\[(?=\s*\d*(e\d*)?\s*$|\s*\d+e\d)/g, '\uff3b');
  // Nor may a whole line imitate our structural markers.
  const MARKERS = { '=': '\uff1d', '-': '\u2013', '#': '\uff03', '(': '\uff08', '<': '\uff1c' };
  const defang = (t) => t.replace(/^(?:==|---|#|\(iframe|<\/?page)/, (m) => MARKERS[m[0]] + m.slice(1));
  const clip = (s, n) => (s.length > n ? s.slice(0, n - 1) + '\u2026' : s);
  const quote = (s, n = 100) => JSON.stringify(clip(clean(s).trim(), n));

  const SECRET_AC = /(^|\s)(current-password|new-password|one-time-code|cc-number|cc-csc|cc-exp(-month|-year)?)(\s|$)/;
  const SECRET_NAME = /passw|passcode|\bpin\b|otp|cvv|cvc|secret|card.?number|security.?code|api.?key|token|\bssn\b/i;
  const isSecret = (el) => {
    if (el.tagName !== 'INPUT' && el.tagName !== 'TEXTAREA') return false;
    if (el.type === 'password') return true;
    if (seenPassword.has(el)) return true;
    if (SECRET_AC.test(el.autocomplete || '')) return true;
    return SECRET_NAME.test(`${el.name} ${el.id} ${el.getAttribute('aria-label') || ''} ${el.placeholder || ''}`);
  };
  // "Show password" toggles flip type to text; remember what was a password.
  const seenPassword = new WeakSet();

  const labelText = (el) => {
    let out = '';
    const visit = (n) => {
      if (out.length > 400) return;
      if (n.nodeType === 3) { out += n.data; return; }
      if (n.nodeType !== 1 || SKIP.has(n.tagName)) return;
      if (n.tagName === 'SELECT' || n.tagName === 'TEXTAREA') return;
      const al = n.getAttribute('aria-label');
      if (al) { out += ' ' + al + ' '; return; }
      if (n.tagName === 'IMG') { out += ' ' + (n.alt || '') + ' '; return; }
      if (n.tagName === 'svg' || n.tagName === 'SVG') { out += ' ' + (n.querySelector('title')?.textContent || '') + ' '; return; }
      if (n.tagName === 'INPUT') { if (/^(button|submit|reset)$/.test(n.type)) out += ' ' + n.value + ' '; return; }
      if (n.checkVisibility && !n.checkVisibility()) return;
      for (const c of (n.shadowRoot || n).childNodes) visit(c);
      out += ' ';
    };
    for (const c of (el.shadowRoot || el).childNodes) visit(c);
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

  const isDisabled = (el) => el.matches(':disabled') || el.getAttribute('aria-disabled') === 'true' || !!el.closest('[inert]');

  // Query strings and fragments routinely carry tokens, so only their presence
  // is reported.
  const shortUrl = (href) => {
    try {
      const u = new URL(href, document.baseURI);
      if (u.protocol === 'javascript:') return '';
      if (u.protocol !== 'http:' && u.protocol !== 'https:') return u.protocol;
      const p = u.pathname + (u.search ? '?\u2026' : '') + (u.hash && u.hash.length > 1 ? clip(u.hash, 24) : '');
      return clip(u.origin === location.origin ? p : u.host + p, 90);
    } catch { return ''; }
  };

  const token = (el, role, name) => {
    let s = `[${docOrdinal}e${idOf(el)} ${role}`;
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

  const snap = () => {
    const lines = [];
    let buf = '';
    let budget = NODE_BUDGET;
    let truncated = false;
    let focused = null;
    const flush = (prefix = '') => {
      const t = buf.replace(/ {2,}/g, ' ').trim();
      buf = '';
      if (t) lines.push(prefix + defang(t));
    };

    const walkChildren = (el, st) => {
      const root = el.shadowRoot;
      if (root) { for (const c of root.childNodes) walk(c, st); return; }
      if (el.tagName === 'SLOT') {
        const a = el.assignedNodes();
        if (a.length) { for (const c of a) walk(c, st); return; }
      }
      for (const c of el.childNodes) walk(c, st);
    };

    // st: { vis: text here is visible, ptr: an ancestor already is a pointer target }
    const walk = (node, st) => {
      if (budget-- <= 0) { truncated = true; return; }
      if (node.nodeType === 3) {
        if (st.vis && node.data.trim()) buf += clean(node.data);
        else if (buf && !buf.endsWith(' ')) buf += ' ';
        return;
      }
      if (node.nodeType !== 1) return;
      const el = node;
      const tag = el.tagName;
      if (SKIP.has(tag)) { if (tag === 'BR') flush(); return; }
      const cs = getComputedStyle(el);
      if (cs.display === 'none') return;
      const vis = cs.visibility === 'visible';

      let role = roleOf(el);
      const native = tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA';
      if (cs.opacity === '0' && !native) return;
      if (!role && !st.ptr && cs.cursor === 'pointer' && vis) role = 'clickable';
      if (!role && (el.hasAttribute('onclick') || el.tabIndex >= 0) && vis && tag !== 'IFRAME' && el !== document.body && el !== document.documentElement) {
        role = el.hasAttribute('onclick') ? 'clickable' : '';
      }
      if (cs.position === 'absolute' || cs.position === 'fixed') {
        // Visually hidden or parked off-screen: a favourite spot for injected text.
        const r = el.getBoundingClientRect();
        if (!native && ((r.width <= 1 && r.height <= 1 && cs.overflow !== 'visible') ||
            r.right + scrollX < -200 || r.bottom + scrollY < -200)) return;
      }

      const display = cs.display;
      const block = !(display.startsWith('inline') || display === 'contents' || display === 'table-cell');
      if (display === 'table-cell' && buf.trim() && !buf.endsWith('| ')) buf += ' | ';

      const h = /^H([1-6])$/.exec(tag) || (el.getAttribute('role') === 'heading' ? [0, el.getAttribute('aria-level') || '2'] : null);
      const lmRole = (el.getAttribute('role') || '').toLowerCase();
      const lm = LANDMARK_ROLES.has(lmRole) ? lmRole : LANDMARK[tag];
      if (lm && vis) {
        flush();
        const n = el.getAttribute('aria-label') || '';
        lines.push(`== ${lm}${n ? ' ' + quote(n, 60) : ''} ==`);
      } else if (block) flush();

      if (el === document.activeElement && el !== document.body) focused = el;

      if (role && vis) {
        const name = nameOf(el);
        const r = el.getBoundingClientRect();
        const sized = r.width > 0 && r.height > 0;
        const leaf = native || role === 'textbox' ||
          !el.querySelector('a[href],button,input,select,textarea,[role=button],[role=link],[role=checkbox],[contenteditable=true]');
        if (sized || native || tag === 'A') {
          if (leaf) {
            if (name || native || role !== 'clickable') buf += ' ' + token(el, role, name) + ' ';
            else walkChildren(el, { vis, ptr: true });
          } else {
            // A container that is itself clickable and holds other controls.
            buf += ' ' + token(el, role, '') + ' ';
            walkChildren(el, { vis, ptr: true });
          }
        } else walkChildren(el, { vis, ptr: true });
      } else if (tag === 'IMG') {
        if (el.alt && vis) buf += ` (img ${quote(el.alt, 80)}) `;
      } else if (tag === 'svg' || tag === 'SVG') {
        const t = el.getAttribute('aria-label') || el.querySelector('title')?.textContent;
        if (t && vis) buf += ` (img ${quote(t, 80)}) `;
      } else if (tag === 'CANVAS' || tag === 'VIDEO' || tag === 'AUDIO') {
        buf += ` [${docOrdinal}e${idOf(el)} ${tag.toLowerCase()}] `;
      } else if (tag === 'IFRAME' || tag === 'FRAME') {
        if (vis) { flush(); lines.push(`(iframe ${quote(el.title || el.name || '', 60)} ${shortUrl(el.src)})`); }
      } else {
        walkChildren(el, { vis, ptr: st.ptr || role === 'clickable' });
      }

      if (block) {
        flush(h ? '#'.repeat(Math.min(6, +h[1] || 2)) + ' ' : tag === 'LI' ? '- ' : '');
      }
    };

    if (document.body) walk(document.body, { vis: true, ptr: false });
    flush();
    // Drop landmark headers that turned out to be empty.
    const out = lines.filter((l, i) => !(l.startsWith('== ') && (i + 1 >= lines.length || lines[i + 1].startsWith('== '))));
    const se = document.scrollingElement || document.documentElement;
    return {
      lines: out,
      title: clean(document.title).trim(),
      url: location.href,
      focused: focused ? `${docOrdinal}e${idOf(focused)}` : null,
      scroll: se ? { y: Math.round(scrollY), h: se.scrollHeight, vh: innerHeight } : null,
      truncated,
    };
  };

  const tick = () => new Promise((r) => { let d = false; const f = () => { if (!d) { d = true; r(); } }; requestAnimationFrame(f); setTimeout(f, 40); });

  const describe = (el) => {
    const role = roleOf(el) || el.tagName.toLowerCase();
    return clip(`${role} ${quote(nameOf(el), 60)}`, 90);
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
    for (let n = b; n; n = n.parentNode || n.host || null) if (n === a) return true;
    return false;
  };

  // What the policy layer needs to know about an element before touching it.
  const facts = (el) => {
    const form = el.form || el.closest('form');
    const role = roleOf(el) || el.tagName.toLowerCase();
    const submits = !!form && ((el.tagName === 'BUTTON' && el.type === 'submit') || (el.tagName === 'INPUT' && /^(submit|image)$/.test(el.type)));
    return {
      role,
      name: clip(clean(nameOf(el)).trim(), 200),
      tag: el.tagName.toLowerCase(),
      type: el.type || '',
      secret: isSecret(el),
      disabled: isDisabled(el),
      submits,
      href: el.closest('a[href]')?.href || null,
      form: form ? {
        action: form.action && typeof form.action === 'string' ? form.action : location.href,
        method: (form.getAttribute('method') || 'get').toLowerCase(),
        hasPassword: !!form.querySelector('input[type=password]'),
        hasPayment: !!form.querySelector('[autocomplete*="cc-"]'),
      } : null,
    };
  };

  const point = async (n) => {
    const el = resolve(n);
    if (!el) return { err: 'STALE_REF' };
    const f = facts(el);
    if (f.disabled) return { err: 'ELEMENT_DISABLED', facts: f };
    let target = el;
    // Custom checkboxes hide the real input and style its label.
    if (el.tagName === 'INPUT' && (el.type === 'checkbox' || el.type === 'radio')) {
      const r = el.getBoundingClientRect();
      const cs = getComputedStyle(el);
      if ((r.width < 2 || r.height < 2 || cs.opacity === '0' || cs.visibility !== 'visible') && el.labels?.length) target = el.labels[0];
    }
    target.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
    let r;
    let prev = null;
    // Wait for the element to stop moving.
    for (let i = 0; i < 25; i++) {
      await tick();
      if (!target.isConnected) return { err: 'STALE_REF' };
      const rs = [...target.getClientRects()].filter((q) => q.width > 0 && q.height > 0);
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
      if (composedContains(target, hit) || composedContains(el, hit)) return { x, y, facts: f };
      obscured = obscured || hit;
    }
    if (!sawViewport) return { err: 'ELEMENT_NOT_VISIBLE', facts: f };
    return { err: 'ELEMENT_OBSCURED', by: obscured ? describe(obscured) : 'unknown', facts: f };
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
      else { try { el.setSelectionRange(el.value.length, el.value.length); } catch { /* email/number inputs */ } }
    }
    return { ok: true, direct, facts: f, empty: el.isContentEditable ? !el.textContent : !el.value };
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
    el.value = v;
    if (el.value !== v && el.type !== 'range') return { err: 'INVALID_VALUE', hint: `${el.type} input rejected the value` };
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

  const selectOption = (n, wanted) => {
    const el = resolve(n);
    if (!el) return { err: 'STALE_REF' };
    const f = facts(el);
    if (el.tagName !== 'SELECT') return { err: 'NOT_A_SELECT', facts: f };
    if (f.disabled) return { err: 'ELEMENT_DISABLED', facts: f };
    const opts = [...el.options];
    const norm = (s) => clean(s).trim().toLowerCase();
    const picked = [];
    for (const w of wanted) {
      const o = opts.find((x) => x.value === w) || opts.find((x) => clean(x.label).trim() === w) ||
        opts.find((x) => norm(x.label) === norm(w));
      if (!o || o.disabled) return { err: 'OPTION_NOT_FOUND', options: opts.slice(0, 200).map((x) => clip(clean(x.label).trim(), 60)) };
      picked.push(o);
    }
    if (el.multiple) for (const o of opts) o.selected = picked.includes(o);
    else el.selectedIndex = picked[0].index;
    fire(el, 'input');
    fire(el, 'change');
    return { ok: true };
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
    const can = (e) => e.scrollHeight > e.clientHeight + 4 && /(auto|scroll|overlay)/.test(getComputedStyle(e).overflowY);
    while (el && !can(el)) el = el.parentElement;
    if (!el) {
      el = document.scrollingElement || document.documentElement;
      if (!n && el.scrollHeight <= el.clientHeight + 4) {
        let best = null; let area = 0;
        for (const e of document.querySelectorAll('div,main,section,ul,article')) {
          if (e.clientHeight > 100 && e.clientWidth * e.clientHeight > area && can(e)) { best = e; area = e.clientWidth * e.clientHeight; }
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
    return clean(document.body?.innerText || '').toLowerCase().includes(want);
  };

  const quietFor = () => performance.now() - lastMutation;
  const factsOf = (n) => { const el = resolve(n); return el ? { facts: facts(el) } : { err: 'STALE_REF' }; };
  const activeFacts = () => { const a = document.activeElement; return a && a !== document.body ? { facts: facts(a) } : { facts: null }; };
  const elementOf = (n) => resolve(n);

  globalThis.__airlock = {
    doc: docOrdinal, snap, point, focusField, focusOnly, setValue, checkTyped, selectOption, checkedState,
    scrollBy, reveal, hasText, quietFor, factsOf, activeFacts, elementOf,
  };
  return docOrdinal;
}
