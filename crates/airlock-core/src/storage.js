// Moves one origin's storage in and out of a page. Evaluates to { dump, load }.
(() => {
  // Per origin. Accounts need their login, not a cache of everything they ever saw.
  const MAX_IDB = 8 << 20;
  const MAX_RECORDS = 5000;

  const b64 = (buf) => {
    const u = new Uint8Array(buf);
    let s = '';
    for (let i = 0; i < u.length; i += 8192) s += String.fromCharCode(...u.subarray(i, i + 8192));
    return btoa(s);
  };
  const unb64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0)).buffer;

  // JSON plus tagged objects for what JSON cannot say. Throws on values that cannot
  // leave the browser, such as non-extractable keys.
  const enc = async (v, depth = 0) => {
    if (depth > 40) throw new Error('too deep');
    const all = (a) => Promise.all(a.map((x) => enc(x, depth + 1)));
    if (v === null || typeof v === 'boolean' || typeof v === 'string') return v;
    if (typeof v === 'number') return Number.isFinite(v) ? v : { $: 'n', v: String(v) };
    if (v === undefined) return { $: 'u' };
    if (typeof v === 'bigint') return { $: 'i', v: String(v) };
    if (Array.isArray(v)) return all(v);
    if (v instanceof Date) return { $: 'd', v: +v };
    if (v instanceof ArrayBuffer) return { $: 'b', v: b64(v) };
    if (ArrayBuffer.isView(v)) return { $: 't', t: v.constructor.name, v: b64(v.buffer.slice(v.byteOffset, v.byteOffset + v.byteLength)) };
    if (v instanceof Map) return { $: 'm', v: await all([...v].flat()) };
    if (v instanceof Set) return { $: 's', v: await all([...v]) };
    if (v instanceof Blob) return { $: 'f', t: v.type, v: b64(await v.arrayBuffer()) };
    const proto = Object.getPrototypeOf(v);
    if (proto !== Object.prototype && proto !== null) throw new Error('unsupported');
    const o = {};
    for (const k of Object.keys(v)) o[k] = await enc(v[k], depth + 1);
    return '$' in v ? { $: 'o', v: o } : o;
  };
  const fields = (o) => {
    const r = {};
    for (const k of Object.keys(o)) Object.defineProperty(r, k, { value: dec(o[k]), enumerable: true, writable: true, configurable: true });
    return r;
  };
  const dec = (v) => {
    if (v === null || typeof v !== 'object') return v;
    if (Array.isArray(v)) return v.map(dec);
    switch (v.$) {
      case undefined: return fields(v);
      case 'n': return Number(v.v);
      case 'u': return undefined;
      case 'i': return BigInt(v.v);
      case 'd': return new Date(v.v);
      case 'b': return unb64(v.v);
      case 't': return v.t === 'DataView' ? new DataView(unb64(v.v)) : new globalThis[v.t](unb64(v.v));
      case 'm': { const f = v.v.map(dec); const m = new Map(); for (let i = 0; i < f.length; i += 2) m.set(f[i], f[i + 1]); return m; }
      case 's': return new Set(v.v.map(dec));
      case 'f': return new Blob([unb64(v.v)], { type: v.t });
      default: return fields(v.v);
    }
  };

  const done = (r) => new Promise((ok, no) => {
    r.onsuccess = () => ok(r.result);
    r.onerror = r.onblocked = () => no(r.error || new Error('blocked'));
  });
  const committed = (tx) => new Promise((ok, no) => { tx.oncomplete = ok; tx.onerror = tx.onabort = () => no(tx.error); });

  const dumpDb = async (info, budget) => {
    const db = await done(indexedDB.open(info.name, info.version));
    try {
      const out = { name: info.name, version: db.version, stores: [] };
      for (const name of db.objectStoreNames) {
        const st = db.transaction(name).objectStore(name);
        const s = {
          name, keyPath: st.keyPath, auto: st.autoIncrement,
          indexes: [...st.indexNames].map((i) => { const x = st.index(i); return [x.name, x.keyPath, x.unique, x.multiEntry]; }),
          rows: [],
        };
        const [n, values, keys] = await Promise.all([done(st.count()), done(st.getAll(null, MAX_RECORDS)), done(st.getAllKeys(null, MAX_RECORDS))]);
        if (n <= MAX_RECORDS) {
          for (let i = 0; i < values.length; i++) {
            const row = await Promise.all([enc(keys[i]), enc(values[i])]).catch(() => null);
            if (!row) continue;
            budget.left -= JSON.stringify(row).length;
            if (budget.left < 0) return null;
            s.rows.push(row);
          }
        }
        out.stores.push(s);
      }
      return out;
    } finally { db.close(); }
  };

  const entries = (area) => { try { return Object.keys(area).map((k) => [k, area.getItem(k)]); } catch { return []; } };

  return {
    async dump(deep) {
      const out = { origin: location.origin, local: entries(localStorage), session: entries(sessionStorage) };
      if (deep) {
        out.idb = [];
        const budget = { left: MAX_IDB };
        for (const info of await indexedDB.databases().catch(() => [])) {
          const db = await dumpDb(info, budget).catch(() => null);
          if (db) out.idb.push(db);
        }
      }
      return JSON.stringify(out);
    },

    async load(origin, state) {
      if (location.origin !== origin) return false;
      for (const [k, v] of state.local) localStorage.setItem(k, v);
      for (const [k, v] of state.session) sessionStorage.setItem(k, v);
      for (const d of state.idb || []) {
        const open = indexedDB.open(d.name, d.version);
        open.onupgradeneeded = () => {
          for (const s of d.stores) {
            const st = open.result.createObjectStore(s.name, { keyPath: s.keyPath, autoIncrement: s.auto });
            for (const [name, path, unique, multiEntry] of s.indexes) st.createIndex(name, path, { unique, multiEntry });
          }
        };
        const db = await done(open);
        for (const s of d.stores) {
          if (!s.rows.length) continue;
          const tx = db.transaction(s.name, 'readwrite');
          const st = tx.objectStore(s.name);
          for (const [k, v] of s.rows) s.keyPath === null ? st.put(dec(v), dec(k)) : st.put(dec(v));
          await committed(tx);
        }
        db.close();
      }
      return true;
    },
  };
})()
