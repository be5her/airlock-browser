import type { Kind, Picture } from "./api";
import { appSays, lang, spoken, t } from "./i18n";
import { arabicLook, arabicStep } from "./lang/steps";
import { plain } from "./text";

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
  | { type: "took-over" | "gave-back" | "paused" | "went-on" }
  /** What the user wrote to an agent in the app, and what that answered. */
  | { type: "told" | "said"; text: string }
  | { type: "signed-in"; error: string | null }
  | { type: "closed"; why: string };

/** Milliseconds since 1970, and what happened then. */
export type Entry = { at: number } & Event;

/**
 * What a user should not miss, most serious first. These have a colour and a name in
 * the list of moments.
 */
const MARKS = [
  "damaged", "refused", "stopped", "sign-in-failed", "unanswered", "allowed", "helped", "took-over", "signed-in", "failed",
] as const;
export type Mark = (typeof MARKS)[number];

export const MARK_NAMES: { readonly [m in Mark]: string } = spoken({}, {
  damaged: "Changed since it was written",
  refused: "You refused",
  stopped: "Airlock stopped something",
  "sign-in-failed": "The login did not work",
  unanswered: "You were asked, without an answer",
  allowed: "You allowed it",
  helped: "You helped",
  "took-over": "You took over",
  "signed-in": "Signed in with the stored login",
  failed: "Did not work",
});

/** One thing the agent did, with all that came of it. */
export interface Moment {
  at: number;
  title: string;
  marks: Mark[];
  entries: (Entry | null)[];
  /** Number of its first entry in the record. */
  first: number;
}

const STARTS = new Set<Event["type"]>([
  "act", "look", "took-over", "gave-back", "paused", "went-on", "told", "said", "closed",
]);

/** Refs such as kqx12 in `[kqx12 button "Save"]` mean nothing to a person. */
export const nameless = (step: string) => step.replace(/\[[a-z]{1,14}\d+ (.*)\]/s, "$1");

const VERBS: [RegExp, string][] = [
  [/^navigate /, "Go to "],
  [/^ask user /, "Ask you: "],
  [/^sign in$/, "Sign in with the stored login"],
  [/^wait (?=\d)/, "Wait "],
  [/^wait (?=")/, "Wait for "],
  [/^(?=(click|type|select|check|press|hover|scroll|wait|back|forward|reload|switch tab|close tab|upload)\b)/, ""],
];

/** A step as a person would say it. Pages have named what it works on, and agents may have made
 *  it up, so it has gone through `plain`. */
export function said(step: string): string {
  const s = plain(nameless(step));
  const verb = VERBS.find(([r]) => r.test(s));
  // Agents can send any word for a step, also one that sounds like Airlock.
  if (!verb) return t("Unknown step “{step}”", { step: s });
  const other = lang() === "ar" && arabicStep(s);
  if (other) return other;
  const text = s.replace(verb[0], verb[1]);
  return text.charAt(0).toUpperCase() + text.slice(1);
}

export function looked(what: string): string {
  const s = plain(nameless(what));
  if (lang() === "ar") return arabicLook(s) ?? t("Looked at {what}", { what: s });
  const names = { page: "Read the page", changes: "Looked at what changed", network: "Read the data the page loaded", screenshot: "Took a picture of the page" };
  const [, mode = "", rest = ""] = /^(\w+)(.*)$/s.exec(s) ?? [];
  return mode in names ? names[mode as keyof typeof names] + rest.replace(/^ find /, ", looking for ") : `Looked at ${s}`;
}

function title(e: Entry | null): string {
  switch (e?.type) {
    case "act": {
      const [first, ...more] = e.steps;
      if (!first) return t("Nothing");
      return more.length ? t("{what} and {n} more", { what: said(first), n: more.length }) : said(first);
    }
    case "look":
      return looked(e.what);
    case "took-over":
      return t("You took over");
    case "gave-back":
      return t("You gave the page back");
    case "paused":
      return t("You paused the agent");
    case "went-on":
      return t("You let it go on");
    case "told":
      return t("You: “{text}”", { text: plain(e.text) });
    case "said":
      return t("Agent: “{text}”", { text: plain(e.text) });
    case "closed":
      return t("Closed: {why}", { why: appSays(plain(e.why)) });
    case undefined:
      return t("Cannot be read");
    default:
      return t("In between");
  }
}

function markOf(e: Entry | null): Mark | null {
  switch (e?.type) {
    case undefined:
      return "damaged";
    case "asked":
      return "unanswered";
    case "answered":
      if (e.outcome === "allowed") return e.kind === "handoff" ? "helped" : "allowed";
      return e.outcome === "denied" ? "refused" : "unanswered";
    case "blocked":
      return "stopped";
    case "took-over":
      return "took-over";
    case "signed-in":
      return e.error ? "sign-in-failed" : "signed-in";
    case "saw":
      return e.failed ? "failed" : null;
    default:
      return null;
  }
}

function marksOf(entries: (Entry | null)[]): Mark[] {
  const all = new Set(entries.map(markOf).filter((m) => m !== null));
  // Asked first, answered later.
  if (all.has("allowed") || all.has("refused") || all.has("helped")) all.delete("unanswered");
  // Then it is no news that the step did not work.
  if (all.has("refused") || all.has("stopped") || all.has("unanswered")) all.delete("failed");
  return MARKS.filter((m) => all.has(m));
}

/** Puts the steps of the agent and their consequences together. */
export function moments(entries: (Entry | null)[]): Moment[] {
  const all: Moment[] = [];
  let at = entries.find((e) => e)?.at ?? 0;
  for (const [i, e] of entries.entries()) {
    at = e?.at ?? at;
    let m = all.at(-1);
    if (!m || !e || STARTS.has(e.type) || m.entries.includes(null)) {
      m = { at, title: title(e), marks: [], entries: [], first: i };
      all.push(m);
    }
    m.entries.push(e);
  }
  for (const m of all) m.marks = marksOf(m.entries);
  return all;
}

/** Everything in an entry that can be looked for. */
function texts(e: Entry | null): string[] {
  switch (e?.type) {
    case "act":
      return e.steps;
    case "look":
      return [e.what];
    case "saw":
      return [e.text];
    case "asked":
      return [e.action, e.host, e.inside ?? "", e.message ?? "", e.page.label, e.page.context, ...e.page.fields.flat(), ...e.files];
    case "passed":
    case "blocked":
      return [e.what, e.why];
    case "signed-in":
      return [e.error ?? ""];
    case "closed":
      return [e.why];
    case "told":
    case "said":
      return [e.text];
    default:
      return [];
  }
}

export type Show = "" | "marked" | "questions" | "trouble";

const SHOW: { [s in Show]: Mark[] | null } = {
  "": null,
  marked: [...MARKS],
  questions: ["allowed", "refused", "unanswered", "helped"],
  trouble: ["damaged", "refused", "stopped", "sign-in-failed", "failed"],
};

const says = (m: Moment) => [m.title, ...m.entries.flatMap(texts)].join("\n").toLowerCase();

/** Those of `words` that a moment has in it. */
export const wordsIn = (m: Moment, words: string[]) => words.filter((w) => says(m).includes(w));

/** Numbers of the moments of one sort that have all `words` in them. */
export function select(all: Moment[], show: Show, words: string[]): number[] {
  const marks = SHOW[show];
  const fits = (m: Moment) => {
    if (marks && !m.marks.some((x) => marks.includes(x))) return false;
    return !words.length || wordsIn(m, words).length === words.length;
  };
  return all.flatMap((m, i) => (fits(m) ? [i] : []));
}

/** The next number in `among` after `n`, or before it. */
export function neighbour(among: number[], n: number, by: 1 | -1): number | undefined {
  return by > 0 ? among.find((i) => i > n) : among.findLast((i) => i < n);
}

/** The moment an entry belongs to. */
export const momentOf = (all: Moment[], entry: number) => Math.max(0, all.findLastIndex((m) => m.first <= entry));

/** The page as it was at a moment, as far as the record knows. */
export interface Then {
  url: string | null;
  /** In the words of the page. */
  title: string;
  /** What the agent got to read at this moment. */
  text: string | null;
  failed: boolean;
  picture: { entry: number; spot: [number, number] | null } | null;
}

const own = (text: string) => text.split("<page untrusted=")[0]!;

export function pageAt(all: Moment[], n: number): Then {
  const then: Then = { url: null, title: "", text: null, failed: false, picture: null };
  const now = all[n];
  for (const [i, e] of (now?.entries ?? []).entries()) {
    if (e?.type === "asked" && e.picture) then.picture = { entry: now!.first + i, spot: e.picture.spot };
    if (e?.type !== "saw") continue;
    then.text = e.text;
    then.failed = e.failed;
    // What it looked at says more than the page as it was before.
    if (e.image != null) then.picture = { entry: now!.first + i, spot: null };
  }
  // Not every result says where it was.
  for (let i = n; i >= 0 && then.url === null; i--)
    for (const e of all[i]!.entries.toReversed()) {
      const url = e?.type === "saw" && /^url: (\S+)$/m.exec(own(e.text))?.[1];
      if (!url) continue;
      then.url = url;
      then.title = /^title: (.*)$/m.exec((e as { text: string }).text.slice(own((e as { text: string }).text).length))?.[1] ?? "";
      break;
    }
  return then;
}

/** The last moment that is not later than `at`. */
export const momentAt = (all: Moment[], at: number) => Math.max(0, all.findLastIndex((m) => m.at <= at));
