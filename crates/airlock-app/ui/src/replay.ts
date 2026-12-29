import type { Kind, Picture } from "./api";

export type Event =
  | { type: "act"; steps: string[] }
  | { type: "look"; what: string }
  | { type: "saw"; text: string; failed: boolean; image?: string }
  | {
      type: "asked";
      id: string;
      kind: Kind | null;
      action: string;
      host: string;
      inside: string | null;
      message: string | null;
      page: { label: string; fields: [string, string][]; context: string };
      files: string[];
      picture?: Picture;
    }
  | { type: "answered"; id: string; kind: Kind | null; outcome: "allowed" | "denied" | "unanswered" | "nobody-there"; lasting: boolean }
  | { type: "passed"; kind: Kind | null; what: string; why: string }
  | { type: "blocked"; what: string; why: string }
  | { type: "took-over" | "gave-back" }
  | { type: "signed-in"; error: string | null }
  | { type: "closed"; why: string };

/** Milliseconds since 1970, and what happened then. */
export type Entry = { at: number } & Event;

/** One thing the agent did, with all that came of it. */
export interface Moment {
  at: number;
  title: string;
  /** Something the user should not miss. */
  mark: "asked" | "stopped" | "damaged" | null;
  entries: (Entry | null)[];
  /** Number of its first entry in the record. */
  first: number;
}

const STARTS = new Set<Event["type"]>(["act", "look", "took-over", "gave-back", "closed"]);

function title(e: Entry | null): string {
  switch (e?.type) {
    case "act":
      return e.steps.length > 1 ? `${e.steps[0]} and ${e.steps.length - 1} more` : (e.steps[0] ?? "Nothing");
    case "look":
      return `look at ${e.what}`;
    case "took-over":
      return "You took over";
    case "gave-back":
      return "You gave the page back";
    case "closed":
      return `Closed: ${e.why}`;
    case undefined:
      return "Cannot be read";
    default:
      return "In between";
  }
}

/** Puts the steps of the agent and their consequences together. */
export function moments(entries: (Entry | null)[]): Moment[] {
  const all: Moment[] = [];
  let at = entries.find((e) => e)?.at ?? 0;
  for (const [i, e] of entries.entries()) {
    at = e?.at ?? at;
    let m = all.at(-1);
    if (!m || !e || STARTS.has(e.type) || m.mark === "damaged") {
      m = { at, title: title(e), mark: null, entries: [], first: i };
      all.push(m);
    }
    m.entries.push(e);
    if (!e) m.mark = "damaged";
    else if (e.type === "blocked" || (e.type === "answered" && e.outcome === "denied")) m.mark = "stopped";
    else if (e.type === "asked") m.mark ??= "asked";
  }
  return all;
}

/** Time since the start, such as 1:05. */
export function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const two = (n: number) => String(n).padStart(2, "0");
  const [h, m] = [Math.floor(s / 3600), Math.floor(s / 60) % 60];
  return h ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}
