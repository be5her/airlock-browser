// Runs in the page's own world before its scripts. The clipboard is the user's and is
// shared with every other program, so pages driven by an agent may not write to it.
(() => {
  const real = Document.prototype.execCommand;
  Object.defineProperty(Document.prototype, 'execCommand', {
    value: function execCommand(name, ...rest) {
      if (/^(copy|cut|paste)$/i.test(String(name))) return false;
      return real.call(this, name, ...rest);
    },
    writable: false,
    configurable: false,
  });
})();
