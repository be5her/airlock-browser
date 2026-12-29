import { type KeyboardEvent as ReactKeyboardEvent, type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { pieces } from "./text";

/** Runs something that can fail, and keeps what came of it for `Outcome`. Calls `after` then. */
export function useTask(after?: () => void) {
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
      after?.();
    }
  }, [after]);
  return { busy, error, done, run };
}

export function Outcome({ of }: { of: { error: string | null; done: string | null } }) {
  if (of.error) return <p className="error" role="alert">{of.error}</p>;
  return of.done ? <p className="done" role="status">{of.done}</p> : null;
}

/** Long enough that the second half of a double click does not confirm. */
const PAUSE = 400;

function Asking(p: ConfirmProps & { close: () => void }) {
  const [ready, setReady] = useState(false);
  const keep = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    // The harmless one. Questions of agents focus nothing at all.
    if (!p.still) keep.current?.focus();
    const t = setTimeout(() => setReady(true), PAUSE);
    return () => clearTimeout(t);
  }, [p.still]);
  return (
    <span
      className={p.about ? "confirm wide" : "confirm"}
      role="group"
      aria-label={p.ask}
      onKeyDown={(e) => {
        if (e.key !== "Escape") return;
        e.stopPropagation();
        p.close();
      }}
    >
      <span><strong>{p.ask}</strong>{p.about && <> {p.about}</>}</span>
      <span className="row">
        <button type="button" className="deny" disabled={!ready} onClick={() => { p.close(); p.onYes(); }}>{p.yes}</button>
        <button type="button" className="quiet" ref={keep} onClick={p.close}>{p.no ?? "Keep"}</button>
      </span>
    </span>
  );
}

interface ConfirmProps {
  ask: string;
  /** What exactly will happen. */
  about?: ReactNode;
  yes: string;
  no?: string;
  onYes: () => void;
  disabled?: boolean;
  /** Moves the focus nowhere. */
  still?: boolean;
  children: ReactNode;
}

/** A button that asks once more in place. */
export function Confirm(p: ConfirmProps) {
  const [asking, setAsking] = useState(false);
  const again = useRef<HTMLButtonElement>(null);
  const back = useRef(false);
  useEffect(() => {
    if (!asking && back.current && !p.still) again.current?.focus();
    back.current = asking;
  }, [asking, p.still]);
  if (asking) return <Asking {...p} close={() => setAsking(false)} />;
  return (
    <button type="button" className="quiet" ref={again} disabled={p.disabled} onClick={() => setAsking(true)}>{p.children}</button>
  );
}

/** A search field. Ctrl+F and / lead to it, Escape empties it. */
export function Search({ value, set, label }: { value: string; set: (v: string) => void; label: string }) {
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => {
    const keys = (e: KeyboardEvent) => {
      const typing = (e.target as HTMLElement).closest?.("input, textarea, select");
      const find = (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "f";
      if (!find && (e.key !== "/" || e.ctrlKey || e.metaKey || e.altKey || typing)) return;
      e.preventDefault();
      field.current?.focus();
      field.current?.select();
    };
    window.addEventListener("keydown", keys);
    return () => window.removeEventListener("keydown", keys);
  }, []);
  return (
    <input
      ref={field}
      type="search"
      className="search"
      aria-label={label}
      placeholder={label}
      title="Ctrl+F"
      autoComplete="off"
      spellCheck={false}
      value={value}
      onChange={(e) => set(e.target.value)}
      onKeyDown={(e) => {
        if (e.key !== "Escape" || !value) return;
        e.stopPropagation();
        e.preventDefault();
        set("");
      }}
    />
  );
}

/** Text with the words marked that were looked for. */
export function Marked({ text, words }: { text: string; words: string[] }) {
  return pieces(text, words).map((t, i) => (i % 2 ? <mark key={i}>{t}</mark> : t));
}

/** Lets the arrow keys go from one row of a list to the next. */
export function arrows(e: ReactKeyboardEvent<HTMLElement>) {
  const by = { ArrowDown: 1, ArrowUp: -1 }[e.key];
  const row = (e.target as HTMLElement).closest("[data-row]");
  if (!by || !row) return;
  const all = [...e.currentTarget.querySelectorAll<HTMLElement>("[data-row]")];
  const next = all[all.indexOf(row as HTMLElement) + by];
  if (!next) return;
  e.preventDefault();
  next.focus();
}
