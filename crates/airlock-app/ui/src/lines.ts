/** Puts the lines of a conversation, or the steps of an agent from outside, into what a
 *  person wants to read. */
import type { Halt, Kind, Line } from "./api";
import { type Entry, looked, said } from "./moments";
import { hostOf } from "./text";

export interface Step {
  at: number;
  text: string;
  failed: boolean;
  /** The user did not allow it. */
  refused: boolean;
  /** Its result has not come yet. */
  open: boolean;
}

export type Item = { at: number; key: number } & (
  | { is: "me" | "agent"; text: string }
  /** Steps in a row. */
  | { is: "did"; steps: Step[]; until: number; host: string | null }
  | {
      is: "asked";
      kind: Kind | null;
      host: string;
      message: string | null;
      outcome: "open" | "allowed" | "denied" | "unanswered";
      lasting: boolean;
      until: number;
    }
  | { is: "steered" | "paused"; until: number | null }
  | { is: "blocked"; host: string; why: string; times: number }
  | { is: "signed-in"; error: string | null }
  | { is: "closed"; why: string }
  | { is: "stopped"; halt: Halt }
  | { is: "model"; name: string }
  | { is: "finished" | "reopened" | "shortened" }
);

/** Where the agent was, in the words of Airlock and not of the page. */
export function urlIn(text: string): string | null {
  const own = text.split("<page untrusted=")[0]!;
  return /^url: (\S+)$/m.exec(own)?.[1] ?? null;
}

type Did = Extract<Item, { is: "did" }>;
type Asked = Extract<Item, { is: "asked" }>;

export function items(lines: (Line | null)[]): Item[] {
  const all: Item[] = [];
  const questions = new Map<string, Asked>();
  type Held = Extract<Item, { is: "steered" | "paused" }>;
  let steering: Held | null = null;
  let pause: Held | null = null;
  // Results come after a question, which stands between them and their step.
  let group: Did | null = null;
  /** Steps whose result is still to come. */
  let waits: Step[] = [];
  const act = (e: Entry, key: number, texts: string[]) => {
    const steps = texts.map((text) => ({ at: e.at, text, failed: false, refused: false, open: true }));
    const last = all.at(-1);
    if (last?.is === "did") {
      last.steps.push(...steps);
      last.until = e.at;
      group = last;
    } else {
      group = { is: "did", at: e.at, key, steps, until: e.at, host: null };
      all.push(group);
    }
    waits = steps;
  };
  for (const [key, e] of lines.entries()) {
    if (!e) continue;
    const { at } = e;
    switch (e.type) {
      case "told":
        all.push({ is: "me", at, key, text: e.text });
        break;
      case "said":
        all.push({ is: "agent", at, key, text: e.text });
        break;
      case "act":
        act(e, key, e.steps.map(said));
        break;
      case "look":
        act(e, key, [looked(e.what)]);
        break;
      case "saw": {
        for (const s of waits) s.open = false;
        const last = waits.at(-1);
        if (last && !last.refused) last.failed = e.failed;
        waits = [];
        const g = group as Did | null;
        const url = urlIn(e.text);
        if (g) {
          g.until = at;
          if (url) g.host = hostOf(url);
        }
        break;
      }
      case "asked": {
        const q: Asked = {
          is: "asked", at, key, kind: e.kind, host: e.host, message: e.message, outcome: "open", lasting: false, until: at,
        };
        questions.set(e.id, q);
        all.push(q);
        break;
      }
      case "answered": {
        const q = questions.get(e.id);
        if (!q) break;
        q.outcome = e.outcome === "nobody-there" ? "unanswered" : e.outcome;
        q.lasting = e.lasting;
        q.until = at;
        // That says why it did not work.
        if (e.outcome === "denied" && e.kind !== "handoff" && waits.length) waits.at(-1)!.refused = true;
        break;
      }
      case "blocked": {
        const last = all.at(-1);
        // Such as "POST https://a.test/x".
        const host = hostOf(e.what.split(" ").at(-1)!);
        // A page may try the same thing again and again.
        if (last?.is === "blocked" && last.why === e.why && last.host === host) last.times++;
        else all.push({ is: "blocked", at, key, host, why: e.why, times: 1 });
        break;
      }
      case "took-over":
        steering = { is: "steered", at, key, until: null };
        all.push(steering);
        break;
      case "gave-back":
        if (steering) steering.until = at;
        steering = null;
        break;
      case "paused":
        pause = { is: "paused", at, key, until: null };
        all.push(pause);
        break;
      case "went-on":
        if (pause) pause.until = at;
        pause = null;
        break;
      case "signed-in":
        all.push({ is: "signed-in", at, key, error: e.error });
        break;
      case "closed":
        // Whatever was still open is over with it.
        if (steering) steering.until = at;
        if (pause) pause.until = at;
        steering = pause = null;
        for (const s of waits) s.open = false;
        for (const q of questions.values()) if (q.outcome === "open") q.outcome = "unanswered";
        all.push({ is: "closed", at, key, why: e.why });
        break;
      case "stopped":
        all.push({ is: "stopped", at, key, halt: e.halt });
        break;
      case "model":
        all.push({ is: "model", at, key, name: e.name });
        break;
      case "finished":
      case "reopened":
      case "shortened":
        all.push({ is: e.type, at, key });
        break;
      case "passed":
        break;
    }
  }
  return all;
}

/** What the plate at the end of a task says. */
export interface Sum {
  steps: number;
  /** Milliseconds from the first line to the last. */
  time: number;
  /** What the user agreed to, by kind. */
  allowed: [kind: Kind | null, times: number][];
  refused: number;
  sites: string[];
  signedIn: boolean;
}

export function sum(lines: (Line | null)[]): Sum {
  const s: Sum = { steps: 0, time: 0, allowed: [], refused: 0, sites: [], signedIn: false };
  const allowed = new Map<Kind | null, number>();
  const sites = new Set<string>();
  const there = lines.filter((l) => l !== null);
  for (const l of there) {
    if (l.type === "act") s.steps += l.steps.length;
    if (l.type === "look") s.steps++;
    if (l.type === "saw") {
      const url = urlIn(l.text);
      if (url) sites.add(hostOf(url));
    }
    if (l.type === "answered" && l.kind !== "handoff") {
      if (l.outcome === "allowed") allowed.set(l.kind, (allowed.get(l.kind) ?? 0) + 1);
      if (l.outcome === "denied") s.refused++;
    }
  }
  s.allowed = [...allowed];
  s.sites = [...sites];
  s.time = (there.at(-1)?.at ?? 0) - (there[0]?.at ?? 0);
  return s;
}

/** One place on the line that shows the course of a session. */
export interface Tick {
  is: "step" | "asked" | "stopped" | "steered" | "end" | "now";
  /** From 0 to 100. */
  at: number;
  /** Also from 0 to 100, for what lasts. */
  wide?: number;
  /** Number of the line it stands for. */
  line?: number;
}

/** Few enough that they can be told apart. */
const TICKS = 14;

/** The course of a session: every moment has the same room, however long it took. */
export function course(lines: (Line | null)[], ended: boolean): Tick[] {
  const seen = lines.flatMap((l, i): { is: "step" | "asked" | "stopped" | "steered"; line: number }[] => {
    switch (l?.type) {
      case "act":
      case "look":
        return [{ is: "step", line: i }];
      case "asked":
        return [{ is: "asked", line: i }];
      case "blocked":
      case "stopped":
        return [{ is: "stopped", line: i }];
      case "answered":
        return l.outcome === "denied" ? [{ is: "stopped", line: i }] : [];
      case "took-over":
        return [{ is: "steered", line: i }];
      default:
        return [];
    }
  });
  const n = seen.length;
  const every = Math.ceil(seen.filter((x) => x.is === "step").length / TICKS);
  let step = 0;
  const ticks: Tick[] = seen.flatMap((x, i) => {
    if (x.is === "step" && step++ % every) return [];
    const at = ((i + 0.5) / n) * 97;
    return [x.is === "steered" ? { ...x, at, wide: Math.max(97 / n, 5) } : { ...x, at }];
  });
  return [...ticks, { is: ended ? "end" : "now", at: 100 }];
}

/** The same from the numbers in a digest. */
export function digestCourse(steps: number, marks: [mark: "asked" | "stopped" | "steered", step: number][], open: boolean): Tick[] {
  const n = Math.max(steps, 1);
  const shown = Math.min(steps, 5);
  const at = (step: number) => Math.min(((step + 0.3) / (n + 1)) * 100, 92);
  const plain: Tick[] = Array.from({ length: shown }, (_, i) => ({ is: "step", at: at(((i + 0.5) / shown) * n) }));
  const special: Tick[] = marks.map(([is, step]) => (is === "steered" ? { is, at: at(step), wide: 12 } : { is, at: at(step) }));
  return [...plain, ...special, { is: open ? "now" : "end", at: 100 }];
}
