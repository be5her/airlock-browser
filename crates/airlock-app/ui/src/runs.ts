/** The running sessions as the sidebar shows them. */
import type { Pending, Session, Status, Trouble } from "./api";
import type { RunState } from "./icons";
import { hostOf, plain } from "./text";

/** A task of the app, or a session of an agent from outside. */
export interface Run {
  /** `t:` and the id of the task, or `s:` and the id of the session. */
  key: string;
  task: Status | null;
  session: Session | null;
  name: string;
  short: string;
  account: string | null;
  copy: boolean;
  /** What its letters and colour come from. */
  site: string;
  /** Where it is now. */
  page: string;
  state: RunState;
  /** The state in words. */
  says: string;
  /** Milliseconds since 1970. */
  started: number;
  questions: Pending[];
}

/** An agent thinks between two steps, so it does not count as idle at once. */
const IDLE = 60;

const minutes = (seconds: number) => (seconds < 3600 ? `${Math.floor(seconds / 60)} min` : `${Math.floor(seconds / 3600)} h`);

/** The first words of what an agent from outside wants to do. */
export function firstWords(goal: string, most: number): string {
  const text = plain(goal).replace(/\s+/g, " ").trim();
  if ([...text].length <= most) return text;
  const cut = [...text].slice(0, most).join("");
  const end = cut.lastIndexOf(" ");
  return `${end > most / 3 ? cut.slice(0, end) : cut}…`;
}

function ofTask(t: Status, s: Session | null): [RunState, string] {
  if (s?.user) return ["you", "you steer"];
  if (t.paused && t.live) return ["idle", "paused"];
  switch (t.state.is) {
    case "working":
      if (t.retry) return ["work", "AI does not answer"];
      return ["work", t.phase === "opening" ? "starting" : "working"];
    case "idle":
      return ["idle", "wrote to you"];
    case "stopped":
      return ["err", t.state.halt.why === "provider" ? "AI stopped" : "stopped"];
    case "finished":
      return ["end", "finished"];
    case "ended":
      return ["end", "ended"];
  }
}

function ofSession(s: Session): [RunState, string] {
  if (s.user) return ["you", "you steer"];
  if (s.paused) return ["idle", "paused"];
  return s.busy || s.idleSeconds < IDLE ? ["work", "working"] : ["idle", `idle ${minutes(s.idleSeconds)}`];
}

const pageOf = (s: Session | null) => hostOf(s?.tabs.find((t) => t.active)?.url ?? "");

/** All of them in the order in which they were started, which never changes. */
export function runs(sessions: Session[], tasks: Status[], pending: Pending[], home: (account: string) => string | undefined): Run[] {
  const asks = (id: string | null | undefined) => pending.filter((q) => q.session === id);
  // The account tells more than a page the agent happens to be on.
  const site = (account: string | null, s: Session | null, url: string | null) =>
    (account && hostOf(home(account) ?? "")) || pageOf(s) || hostOf(url ?? "");
  const all: Run[] = tasks.map((t) => {
    const session = sessions.find((s) => s.id === t.session) ?? null;
    const questions = asks(t.session);
    const [state, says] = questions.length && !session?.user ? (["ask", "asks you"] as const) : ofTask(t, session);
    const { account, copy, url } = t.order;
    return {
      key: `t:${t.id}`, task: t, session, name: plain(t.name), short: plain(t.short), account, copy,
      site: site(account, session, url), page: pageOf(session), state, says, started: t.created * 1000, questions,
    };
  });
  for (const s of sessions) {
    if (s.task !== null) continue;
    const questions = asks(s.id);
    const [state, says] = questions.length && !s.user ? (["ask", "asks you"] as const) : ofSession(s);
    const name = firstWords(s.goal, 60) || (s.account ? plain(s.account) : "Session without a goal");
    all.push({
      key: `s:${s.id}`, task: null, session: s, name, short: firstWords(name, 18), account: s.account, copy: s.copy,
      site: site(s.account, s, null), page: pageOf(s), state, says, started: s.started, questions,
    });
  }
  return all.sort((a, b) => a.started - b.started);
}

/** A task whose browser has closed keeps the letters it had before. */
export function keepSites(all: Run[], known: Map<string, string>): Run[] {
  return all.map((r) => {
    if (r.site) known.set(r.key, r.site);
    return r.site ? r : { ...r, site: known.get(r.key) ?? "" };
  });
}

/** Who keeps a place when there is not enough room: what is open and what needs the user, then
 *  what has stopped, then the calm ones. */
const RANK: Record<RunState, number> = { you: 0, ask: 1, err: 2, work: 3, idle: 4, end: 5 };

/** Divides them into those with a place and the others. Both keep their order. */
export function fit(all: Run[], room: number, over: number, open: string | null): [Run[], Run[]] {
  if (all.length <= room) return [all, []];
  const rank = (r: Run) => (r.key === open ? -1 : RANK[r.state]);
  const first = all.map((r, i) => [r, i] as const).sort(([a, i], [b, j]) => rank(a) - rank(b) || i - j);
  const kept = new Set(first.slice(0, Math.max(over, 1)).map(([r]) => r));
  return [all.filter((r) => kept.has(r)), all.filter((r) => !kept.has(r))];
}

/** What is wrong with the AI providers, in words for the sidebar. */
export function providerWarning(
  troubles: { [provider: string]: Trouble },
  names: ReadonlyMap<string, string>,
  tasks: Status[],
): { stopped: number; lines: string[] } | null {
  const bad = Object.entries(troubles);
  if (!bad.length) return null;
  const waits = tasks.filter((t) => t.state.is === "stopped" && t.state.halt.why === "provider").length;
  const [id, trouble] = bad[0]!;
  const what = bad.length > 1 ? `${bad.length} AI providers fail` : `${names.get(id) ?? "AI provider"}: ${TROUBLES[trouble.kind].short}`;
  return { stopped: waits, lines: waits ? [what, `${waits} ${waits === 1 ? "task" : "tasks"} stopped`] : [what] };
}

/** What a provider's trouble means for the user. */
export const TROUBLES: { [k in Trouble["kind"]]: { short: string; about: string } } = {
  "key-refused": { short: "key refused", about: "does not accept the key. It was probably deleted there." },
  "not-allowed": { short: "not allowed", about: "does not allow this key to use the model." },
  "no-credit": { short: "out of credit", about: "says that your account has no credit left." },
  limit: { short: "limit reached", about: "says that there were too many requests." },
  unreachable: { short: "not reachable", about: "cannot be reached. The internet connection or the server may be down." },
  overloaded: { short: "overloaded", about: "has too much to do at the moment, or has a fault." },
  "model-gone": { short: "model gone", about: "does not have this model any more." },
  "too-long": { short: "too long", about: "cannot read a conversation of this length." },
  declined: { short: "declined", about: "declined to go on with this." },
  odd: { short: "odd answer", about: "answered in a way that Airlock does not understand." },
};

const COLOURS = [
  "#3B2A4A", "#20303F", "#0C4A52", "#8C1A47", "#1F5A8C", "#6B4A1B", "#A33A12", "#0E5A4A", "#444B55", "#5B3A8C", "#2F5D1E", "#7A2E2E",
];
/** Ends of addresses that say nothing about who it is. */
const COMMON = new Set(["co", "com", "org", "net", "gov", "ac", "edu", "or", "ne"]);

/** Two letters and a colour for a site. White text is readable on all of them. */
export function mark(site: string): [letters: string, colour: string] {
  const host = site.replace(/:\d+$/, "");
  const parts = /^[\d.]+$/.test(host) || !host.includes(".") ? [host] : host.split(".").slice(0, -1);
  while (parts.length > 1 && COMMON.has(parts.at(-1)!)) parts.pop();
  const name = parts.at(-1) ?? "";
  const letters = [...name.replace(/[^\p{L}\p{N}]/gu, "")].slice(0, 2);
  let n = 0;
  for (const c of name) n = (n * 31 + c.codePointAt(0)!) >>> 0;
  if (!letters.length) return ["··", "#4A5560"];
  return [letters[0]!.toUpperCase() + (letters[1] ?? ""), COLOURS[n % COLOURS.length]!];
}
