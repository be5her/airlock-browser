import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, type Digest, type Health, type History, type Overview } from "./api";

/** Records that are read in one go. Together with their pictures they can be large. */
const BATCH = 8;

/** The history as far as it was read. None of it outlives the window or a locked vault. */
export interface Past {
  history: History | null;
  error: string | null;
  digests: ReadonlyMap<string, Digest>;
  /** Records that could not be read at all. */
  unread: ReadonlySet<string>;
  reload: () => Promise<void>;
  /** Asks for what came of these sessions, the first ones first. */
  want: (names: string[]) => void;
  /** Takes over what a check of all records found. */
  judge: (bad: [name: string, health: Health][]) => void;
}

export function usePast(o: Overview | null): Past {
  const [history, setHistory] = useState<History | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [digests, setDigests] = useState<ReadonlyMap<string, Digest>>(new Map());
  const [unread, setUnread] = useState<ReadonlySet<string>>(new Set());
  const queue = useRef<string[]>([]);
  const asked = useRef(new Set<string>());
  const unfinished = useRef(new Set<string>());
  /** Changes when everything has to be forgotten. */
  const turn = useRef(0);
  const reading = useRef(false);

  const reload = useCallback(async () => {
    const mine = turn.current;
    try {
      const h = await api.history();
      if (mine !== turn.current) return;
      // More has happened in these since.
      for (const name of unfinished.current) asked.current.delete(name);
      unfinished.current.clear();
      // What was deleted is not to be known any longer.
      const there = new Set(h.sessions.map((s) => s.name));
      queue.current = queue.current.filter((n) => there.has(n));
      setDigests((old) => new Map([...old].filter(([n]) => there.has(n))));
      setUnread((old) => new Set([...old].filter((n) => there.has(n))));
      setHistory(h);
      setError(null);
    } catch (e) {
      if (mine === turn.current) setError(String(e));
    }
  }, []);

  const read = useCallback(async () => {
    if (reading.current) return;
    reading.current = true;
    while (queue.current.length) {
      const mine = turn.current;
      const names = queue.current.splice(0, BATCH);
      const got: Digest[] = [];
      const bad: string[] = [];
      try {
        got.push(...(await api.digests(names)));
      } catch {
        // One that cannot be read must not hide the others.
        for (const n of names) await api.digests([n]).then((d) => got.push(...d), () => bad.push(n));
      }
      // One without an answer was deleted meanwhile, unless it is still listed.
      const missing = names.filter((n) => !bad.includes(n) && !got.some((d) => d.name === n));
      const listed = missing.length ? await api.history().catch(() => null) : null;
      if (mine !== turn.current) continue;
      if (listed) {
        bad.push(...missing.filter((n) => listed.sessions.some((s) => s.name === n)));
        void reload();
      } else bad.push(...missing);
      for (const d of got) if (d.health.state === "open") unfinished.current.add(d.name);
      setDigests((old) => new Map([...old, ...got.map((d) => [d.name, d] as const)]));
      if (bad.length) setUnread((old) => new Set([...old, ...bad]));
    }
    reading.current = false;
  }, [reload]);

  const want = useCallback(
    (names: string[]) => {
      const fresh = names.filter((n) => !asked.current.has(n));
      for (const n of fresh) asked.current.add(n);
      queue.current.push(...fresh);
      void read();
    },
    [read],
  );

  const judge = useCallback((bad: [string, Health][]) => {
    const found = new Map(bad);
    setDigests((old) => {
      const health = (d: Digest) => found.get(d.name) ?? (d.health.state === "open" ? d.health : { state: "whole" as const });
      return new Map([...old].map(([n, d]) => [n, { ...d, health: health(d) }]));
    });
  }, []);

  const off = !o || o.locked;
  const running = o?.sessions.map((s) => s.id).sort().join() ?? "";
  useEffect(() => {
    if (off) return;
    void reload();
    // The record of a session begins and ends a moment later than the session.
    const t = setTimeout(() => void reload(), 3000);
    return () => clearTimeout(t);
  }, [off, running, reload]);
  useEffect(() => {
    if (!off) return;
    turn.current++;
    queue.current = [];
    asked.current.clear();
    unfinished.current.clear();
    setHistory(null);
    setError(null);
    setDigests(new Map());
    setUnread(new Set());
  }, [off]);

  return useMemo(
    () => ({ history, error, digests, unread, reload, want, judge }),
    [history, error, digests, unread, reload, want, judge],
  );
}
