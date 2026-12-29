// Installed in our isolated world before any page script runs. Remembers every
// field that has ever been a password, so un-masking one does not reveal it.
(() => {
  const seen = globalThis.__airlockPasswords = new WeakSet();
  new MutationObserver((records) => {
    for (const r of records) {
      if ((r.oldValue || '').toLowerCase() === 'password') seen.add(r.target);
    }
  }).observe(document, { subtree: true, attributes: true, attributeFilter: ['type'], attributeOldValue: true });
})();
