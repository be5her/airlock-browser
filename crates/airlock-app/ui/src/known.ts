import type { Account, Digest, Guard, PastSession, Session } from "./api";
import { searchWords } from "./text";

/** `expired` is a guess from what the last session was told. */
export type AccountState = "in-use" | "expired" | "signed-out" | "ready";

/** An account, and what sessions tell about it. */
export interface Known {
  a: Account;
  state: AccountState;
  /** The session that has it now. */
  session: Session | null;
  /** Read-only copies of it that are open. */
  copies: Session[];
  /** Its sessions, latest first. */
  past: PastSession[];
  /** Seconds since 1970 of its last use, as far as the history goes. */
  used: number | null;
}

/** The record that tells whether the login was good last time. */
export const lastOwn = (past: PastSession[]) => past.find((p) => !p.copy && !p.open);

export function know(a: Account, sessions: Session[], all: PastSession[], digests: ReadonlyMap<string, Digest>): Known {
  const mine = sessions.filter((s) => s.account === a.alias);
  const session = mine.find((s) => !s.copy) ?? null;
  // An account that is gone may have had the same name.
  const past = all.filter((p) => p.account === a.alias && p.at >= a.created);
  const last = lastOwn(past);
  const d = last && digests.get(last.name);
  // It is saved when a session ends, so anything later is a new login.
  const expired = d?.login === false && (a.saved ?? 0) <= Math.floor(d.until / 1000);
  const state = session ? "in-use" : a.saved === null ? "signed-out" : expired ? "expired" : "ready";
  const latest = past[0];
  const until = latest && digests.get(latest.name)?.until;
  return {
    a,
    state,
    session,
    copies: mine.filter((s) => s.copy),
    past,
    used: latest ? Math.max(latest.at, Math.floor((until ?? 0) / 1000)) : null,
  };
}

export type StateFilter = "" | "needs-you" | "in-use" | "ready" | "unused";
export type Order = "name" | "used";

export interface AccountFilters {
  query: string;
  state: StateFilter;
  guard: "" | Guard;
  order: Order;
}

export const ALL_ACCOUNTS: AccountFilters = { query: "", state: "", guard: "", order: "name" };

export const needsYou = (k: Known) => k.state === "signed-out" || k.state === "expired";

const STATES: Record<StateFilter, (k: Known) => boolean> = {
  "": () => true,
  "needs-you": needsYou,
  "in-use": (k) => k.state === "in-use" || k.copies.length > 0,
  ready: (k) => !needsYou(k),
  unused: (k) => k.used === null && k.state !== "in-use",
};

export function pick(all: Known[], f: AccountFilters): Known[] {
  const words = searchWords(f.query);
  const says = (k: Known) => [k.a.alias, k.a.home, k.a.login ?? "", ...k.a.sites].join("\n").toLowerCase();
  const by = (x: Known, y: Known) =>
    (f.order === "used" ? (y.used ?? 0) - (x.used ?? 0) : 0) ||
    x.a.alias.localeCompare(y.a.alias, undefined, { sensitivity: "base", numeric: true });
  return all
    .filter((k) => STATES[f.state](k) && (!f.guard || k.a.guard === f.guard))
    .filter((k) => words.every((w) => says(k).includes(w)))
    .sort(by);
}
