import type { Digest, Kind, PastSession } from "./api";
import type { Mark } from "./moments";
import { count, dayName, hostOf, midnight, searchWords } from "./text";
import { t } from "./i18n";

/** What must have happened in a session for it to be listed. */
export type What =
  | "" | "asked" | "allowed" | "refused" | "unanswered" | "help" | "stopped" | "failed" | "took-over" | "expired" | "damaged";

export interface HistoryFilters {
  query: string;
  /** Empty for any, `none` for sessions without one, or `is:` and its name. */
  account: string;
  site: string;
  /** Empty for any, `today`, `yesterday`, `week`, or a date such as 2026-12-28. */
  when: string;
  what: What;
  /** What it wanted to do. */
  kind: "" | Kind;
  /** Whether the task was given in the app. */
  from: "" | "here" | "outside";
}

export const ALL_SESSIONS: HistoryFilters = { query: "", account: "", site: "", when: "", what: "", kind: "", from: "" };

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

const WHAT: Record<Exclude<What, "">, (d: Digest) => boolean> = {
  asked: (d) => d.asked > 0,
  allowed: (d) => d.allowed > 0,
  refused: (d) => d.refused > 0,
  unanswered: (d) => d.unanswered > 0,
  help: (d) => d.help > 0,
  stopped: (d) => d.stopped > 0,
  failed: (d) => d.failed > 0,
  "took-over": (d) => d.tookOver > 0,
  expired: (d) => d.login === false,
  damaged: (d) => d.health.state === "altered" || d.health.state === "cut-short",
};

/** Sites of a session, as far as they are known. */
export function sitesOf(p: PastSession, d: Digest | undefined): string[] {
  if (d) return d.sites;
  const first = hostOf(p.url ?? "").replace(/:\d+$/, "");
  return first ? [first] : [];
}

/** Whether a session passes everything but the search. `null` while that is not known. */
export function passes(p: PastSession, d: Digest | undefined, f: HistoryFilters, now: number): boolean | null {
  if (f.account === "none" ? p.account !== null : f.account && f.account !== `is:${p.account}`) return false;
  if (f.from && (f.from === "here") !== (p.task !== null)) return false;
  const [from, to] = span(f.when, now);
  const until = p.open ? now : Math.max(p.at * 1000, d?.until ?? 0);
  if (p.at * 1000 >= to || until < from) return false;
  if (!f.site && !f.what && !f.kind) return true;
  if (!d) return null;
  return (!f.site || d.sites.includes(f.site)) && (!f.what || WHAT[f.what](d)) && (!f.kind || d.kinds.includes(f.kind));
}

/** Whether the words are all in what the list itself shows. */
export function listed(p: PastSession, d: Digest | undefined, query: string, name = ""): boolean {
  const says = [name, p.account ?? "", p.goal, p.url ?? "", p.agent ?? "", ...sitesOf(p, d)].join("\n").toLowerCase();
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
    [d.refused, "refused", t("You refused {refused}", { refused: d.refused })],
    [d.allowed, "allowed", t("Allowed {allowed}", { allowed: d.allowed })],
    [d.unanswered, "unanswered", d.unanswered === 1 ? t("No answer came") : t("{n} without an answer", { n: d.unanswered })],
    [d.stopped, "stopped", t("Airlock stopped {stopped}", { stopped: d.stopped })],
    [d.tookOver, "took-over", t("You steered")],
    [d.help, "helped", d.help === 1 ? t("Asked for help") : t("Asked for help {times}", { times: count(d.help, "time") })],
    [d.login === false ? 1 : 0, "sign-in-failed", t("Login expired")],
    [d.failed, "failed", t("{steps} failed", { steps: count(d.failed, "step") })],
  ];
  return all.filter(([n]) => n > 0).map(([, mark, text]) => ({ mark, text }));
}
