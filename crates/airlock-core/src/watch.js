// Installed in our isolated world before any page script runs. Remembers every
// field that has ever been a password, so un-masking one does not reveal it, and
// which scripts were added and have not run yet.
(() => {
  const seen = globalThis.__airlockPasswords = new WeakSet();
  new MutationObserver((records) => {
    for (const r of records) {
      if ((r.oldValue || '').toLowerCase() === 'password') seen.add(r.target);
    }
  }).observe(document, { subtree: true, attributes: true, attributeFilter: ['type'], attributeOldValue: true });

  // Element -> when it was added. A script can have arrived long before it runs.
  const scripts = globalThis.__airlockScripts = new Map();
  const attr = (el, name) => Element.prototype.getAttribute.call(el, name);
  const over = (e) => scripts.delete(e.currentTarget);
  const added = (el) => {
    if (!attr(el, 'src') || el.hasAttribute('nomodule') || !/^$|javascript|^module$/i.test(attr(el, 'type') || '')) return;
    scripts.set(el, performance.now());
    // At the element itself: many are taken out of the document before they are done.
    for (const type of ['load', 'error']) el.addEventListener(type, over, { once: true });
  };
  new MutationObserver((records) => {
    for (const r of records) {
      for (const n of r.addedNodes) {
        if (n instanceof HTMLScriptElement) added(n);
        else if (n instanceof Element && n.firstElementChild) for (const el of Element.prototype.getElementsByTagName.call(n, 'script')) added(el);
      }
    }
  }).observe(document, { subtree: true, childList: true });
})();
