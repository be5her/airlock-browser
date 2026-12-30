import type { Digest, Kind, PastSession } from "./api";
import type { Mark } from "./replay";
import { count, dayName, hostOf, midnight, searchWords } from "./text";

/** What must have happened in a session for it to be listed. */
export type What =
  | "" | "asked" | "allowed" | "refused" | "unanswered" | "help" | "stopped" | "failed" | "took-over" | "damaged"
  | `kind:${Kind}`;

export interface HistoryFilters {
  query: string;
  /** Empty for any, `none` for sessions without one, or `is:` and its name. */
  account: string;
  site: string;
  /** Empty for any, `today`, `yesterday`, `week`, or a date such as 2026-12-28. */
  when: string;
  what: What;
}

export const ALL_SESSIONS: HistoryFilters = { query: "", account: "", site: "", when: "", what: "" };

/** From when until when, in milliseconds since 1970. */
export function span(when: string, now: number): [number, number] {
  switch (when) {
    case "":
      return [0, Infinity];
    case "today":
      return [midnight(now), Infinity];
    case "yesterday":
      return [midnight(now, -1), midnight(now)];
    case "week":
      return [midnight(now, -6), Infinity];
    default: {
      const [y, m, d] = when.split("-").map(Number);
      if (!y || !m || !d) return [0, Infinity];
      return [new Date(y, m - 1, d).getTime(), new Date(y, m - 1, d + 1).getTime()];
    }
  }
}

const WHAT: Record<Exclude<What, "" | `kind:${Kind}`>, (d: Digest) => boolean> = {
  asked: (d) => d.asked > 0,
  allowed: (d) => d.allowed > 0,
  refused: (d) => d.refused > 0,
  unanswered: (d) => d.unanswered > 0,
  help: (d) => d.help > 0,
  stopped: (d) => d.stopped > 0,
  failed: (d) => d.failed > 0,
  "took-over": (d) => d.tookOver > 0,
  damaged: (d) => d.health.state === "altered" || d.health.state === "cut-short",
};

function happened(d: Digest, what: What) {
  if (!what) return true;
  if (what.startsWith("kind:")) return d.kinds.includes(what.slice(5) as Kind);
  return WHAT[what as keyof typeof WHAT](d);
}

/** Sites of a session, as far as they are known. */
export function sitesOf(p: PastSession, d: Digest | undefined): string[] {
  if (d) return d.sites;
  const first = hostOf(p.url ?? "").replace(/:\d+$/, "");
  return first ? [first] : [];
}

/** Whether a session passes everything but the search. `null` while that is not known. */
export function passes(p: PastSession, d: Digest | undefined, f: HistoryFilters, now: number): boolean | null {
  if (f.account === "none" ? p.account !== null : f.account && f.account !== `is:${p.account}`) return false;
  const [from, to] = span(f.when, now);
  const until = p.open ? now : Math.max(p.at * 1000, d?.until ?? 0);
  if (p.at * 1000 >= to || until < from) return false;
  if (!f.site && !f.what) return true;
  if (!d) return null;
  return (!f.site || d.sites.includes(f.site)) && happened(d, f.what);
}

/** Whether the words are all in what the list itself shows. */
export function listed(p: PastSession, d: Digest | undefined, query: string): boolean {
  const says = [p.account ?? "", p.goal, p.url ?? "", ...sitesOf(p, d)].join("\n").toLowerCase();
  return searchWords(query).every((w) => says.includes(w));
}

export function byDay(sessions: PastSession[], now: number): { day: string; sessions: PastSession[] }[] {
  const all: { day: string; sessions: PastSession[] }[] = [];
  for (const p of sessions) {
    const day = dayName(p.at * 1000, now);
    const last = all.at(-1);
    if (last?.day === day) last.sessions.push(p);
    else all.push({ day, sessions: [p] });
  }
  return all;
}

/** The sites of all sessions, most often used first. */
export function allSites(digests: Iterable<Digest>): string[] {
  const n = new Map<string, number>();
  for (const d of digests) for (const s of d.sites) n.set(s, (n.get(s) ?? 0) + 1);
  return [...n].sort(([a, x], [b, y]) => y - x || a.localeCompare(b)).map(([s]) => s);
}

/** What the user should know about a session at a glance. */
export function facts(d: Digest): { mark: Mark; text: string }[] {
  const all: [number, Mark, string][] = [
    [d.refused, "refused", `you refused ${d.refused}`],
    [d.allowed, "allowed", `you allowed ${d.allowed}`],
    [d.unanswered, "unanswered", `${d.unanswered} without an answer`],
    [d.stopped, "stopped", `Airlock stopped ${d.stopped}`],
    [d.tookOver, "took-over", "you took over"],
    [d.help, "helped", d.help === 1 ? "asked for your help" : `asked for your help ${d.help} times`],
    [d.login === false ? 1 : 0, "sign-in-failed", "login expired"],
    [d.failed, "failed", `${count(d.failed, "step")} failed`],
  ];
  return all.filter(([n]) => n > 0).map(([, mark, text]) => ({ mark, text }));
}
