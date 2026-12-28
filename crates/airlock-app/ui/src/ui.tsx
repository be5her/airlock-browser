import { type ReactNode, useCallback, useState } from "react";

/** Runs something that can fail, and keeps what came of it for `Outcome`. */
export function useTask() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const run = useCallback(async (f: () => Promise<string | void>) => {
    setBusy(true);
    setError(null);
    setDone(null);
    try {
      setDone((await f()) || null);
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setBusy(false);
    }
  }, []);
  return { busy, error, done, run };
}

export function Outcome({ of }: { of: { error: string | null; done: string | null } }) {
  if (of.error) return <p className="error" role="alert">{of.error}</p>;
  return of.done ? <p className="done" role="status">{of.done}</p> : null;
}

/** A button that asks once more in place. */
export function Confirm(p: { ask: string; yes: string; no?: string; onYes: () => void; disabled?: boolean; children: ReactNode }) {
  const [asking, setAsking] = useState(false);
  if (!asking)
    return <button className="quiet" disabled={p.disabled} onClick={() => setAsking(true)}>{p.children}</button>;
  return (
    <span className="confirm">
      {p.ask}
      <button className="deny" onClick={() => { setAsking(false); p.onYes(); }}>{p.yes}</button>
      <button className="quiet" onClick={() => setAsking(false)}>{p.no ?? "Keep"}</button>
    </span>
  );
}
