import { useCallback, useEffect, useRef, useState } from "react";
import { api, type Line, type Status, useEvent, type View } from "./api";
import type { Entry } from "./moments";

/** Calls `read` again and again, but never twice at the same time. */
function usePolling(read: () => Promise<void>, every: number) {
  const reading = useRef(false);
  const more = useRef(false);
  const run = useCallback(async () => {
    more.current = true;
    if (reading.current) return;
    reading.current = true;
    while (more.current) {
      more.current = false;
      await read();
    }
    reading.current = false;
  }, [read]);
  useEffect(() => {
    void run();
    const t = setInterval(() => document.hidden || void run(), every);
    return () => clearInterval(t);
  }, [run, every]);
  return run;
}

export interface Talk {
  status: Status;
  lines: Line[];
  draft: string;
}

/** A conversation, as it grows. Only what is new is fetched. */
export function useTalk(id: string): { talk: Talk | null; error: string | null; refresh: () => void } {
  const [talk, setTalk] = useState<Talk | null>(null);
  const [error, setError] = useState<string | null>(null);
  const lines = useRef<Line[]>([]);
  const read = useCallback(async () => {
    try {
      let v: View = await api.taskView(id, lines.current.length);
      // It was replaced by one that is shorter.
      if (v.total < lines.current.length) {
        lines.current = [];
        v = await api.taskView(id, 0);
      }
      if (v.lines.length) lines.current = [...lines.current, ...v.lines];
      setTalk({ status: v, lines: lines.current, draft: v.draft });
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, [id]);
  const run = usePolling(read, 3000);
  const refresh = useCallback(() => void run(), [run]);
  useEvent("tasks", refresh);
  useEvent("changed", refresh);
  return { talk, error, refresh };
}

/** What an agent does in a session, in short, as it goes on. */
export function useEntries(session: string | null, every: number): Entry[] {
  const [all, setAll] = useState<Entry[]>([]);
  const had = useRef<{ session: string | null; entries: Entry[] }>({ session: null, entries: [] });
  const read = useCallback(async () => {
    // What a session did stays when it is over.
    if (!session) return;
    if (had.current.session !== session) {
      had.current = { session, entries: [] };
      setAll([]);
    }
    const now = had.current;
    const more = await api.entries(session, now.entries.length).catch(() => []);
    if (!more.length || had.current !== now) return;
    now.entries = [...now.entries, ...more];
    setAll(now.entries);
  }, [session]);
  const run = usePolling(read, every);
  useEvent("changed", useCallback(() => void run(), [run]));
  return all;
}
