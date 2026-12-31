/** The language of the app. The English text is the key of its translation, so a text without
 *  one does not compile. */
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createElement, Fragment, type ReactNode, useEffect, useState, useSyncExternalStore } from "react";
import { AR, NOUNS } from "./lang/ar";
import { SAYS } from "./lang/says";

export type Lang = "en" | "ar";
export type Text = keyof typeof AR;
export type Noun = keyof typeof NOUNS;
type Value = string | number | null | undefined;

let now: Lang = "en";
const all = new Set<() => void>();

export const lang = () => now;

export function setLang(l: Lang) {
  now = l;
  if (typeof document !== "undefined") {
    document.documentElement.lang = l;
    document.documentElement.dir = l === "ar" ? "rtl" : "ltr";
  }
  for (const f of all) f();
}

const listenTo = (f: () => void) => {
  all.add(f);
  return () => void all.delete(f);
};

/** For the root of a window: draws it again in another language. False until the language is known. */
export function useLang(): boolean {
  useSyncExternalStore(listenTo, lang);
  const [known, setKnown] = useState(false);
  useEffect(() => {
    // English is better than an empty window.
    const read = () => void invoke<Lang>("language").then(setLang, console.error).finally(() => setKnown(true));
    read();
    const off = listen("language", read);
    return () => void off.then((f) => f());
  }, []);
  return known;
}

/** For dates and numbers. Digits are the same in both languages, as they are on most sites. */
export const locale = () => (now === "ar" ? "ar-u-nu-latn-ca-gregory" : "en");

/** Keeps a name or an address from mixing with the text around it that runs the other way. */
export const apart = (s: string) => (now === "ar" && s ? `\u2068${s}\u2069` : s);

const show = (v: Value) => (typeof v === "string" ? apart(v) : String(v ?? ""));

const fill = (text: string, values: { [name: string]: Value }) => text.replace(/\{(\w+)\}/g, (_, name: string) => show(values[name]));

/** A text in the language of the app. Give it what pages say only after `plain`, which would
 *  take out what keeps the directions apart. */
export const t = (text: Text, values: { [name: string]: Value } = {}): string => fill(now === "ar" ? AR[text] : text, values);

type Part = ReactNode | ((inner: ReactNode) => ReactNode);

/** The same with elements in it: `<b>` is bold, `<other>` is whatever function has that name. */
export function rich(text: Text, parts: { [name: string]: Part } = {}): ReactNode {
  const build = (s: string): ReactNode[] =>
    [...s.split(/(<(\w+)>.*?<\/\2>|\{\w+\})/s)].flatMap((piece, i, whole): ReactNode[] => {
      // Every third one is the name inside the one before it.
      if (i % 3 === 2 || !piece) return [];
      if (i % 3 === 0) return [piece];
      const name = whole[i + 1];
      const key = String(i);
      if (!name) {
        const v = parts[piece.slice(1, -1)] as ReactNode;
        return [createElement(Fragment, { key }, typeof v === "string" ? apart(v) : v)];
      }
      const inner = createElement(Fragment, null, ...build(piece.slice(name.length + 2, -name.length - 3)));
      const make = parts[name];
      return [createElement(Fragment, { key }, typeof make === "function" ? make(inner) : createElement(name, null, inner))];
    });
  return createElement(Fragment, null, ...build(now === "ar" ? AR[text] : text));
}

const FORMS = ["one", "two", "few", "many", "other"];
const rules = new Intl.PluralRules("ar");

/** Such as "1 step" or "3 steps". */
export function count(n: number, one: Noun, many = `${one}s`): string {
  if (now === "en") return `${n} ${n === 1 ? one : many}`;
  // There is no form of its own for zero.
  const form = Math.max(FORMS.indexOf(rules.select(n)), 0);
  return fill(NOUNS[one][n === 0 ? 4 : form]!, { n });
}

/** Such as "Ada, my-shop". Leaves out what is not there. */
export const listOf = (parts: (string | false | null | undefined)[]) =>
  parts.filter((p) => typeof p === "string" && p !== "").map((p) => apart(p as string)).join(now === "ar" ? "، " : ", ");

/** Such as "Ada and Bo". */
export const allOf = (parts: string[]) => parts.map(apart).join(now === "ar" ? " و" : " and ");

/** Adds texts to an object, each in the language there is when it is read. */
export function spoken<B extends object, T extends { [name: string]: Text }>(base: B, texts: T): B & { readonly [k in keyof T]: string } {
  for (const [name, text] of Object.entries(texts)) Object.defineProperty(base, name, { get: () => t(text), enumerable: true });
  return base as B & { [k in keyof T]: string };
}

const escaped = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
/** What the rest of the app says in English, with the most exact ones first. */
const known = Object.entries(SAYS)
  .sort(([a], [b]) => Number(a.includes("{")) - Number(b.includes("{")) || b.length - a.length)
  .map(([en, ar]) => {
    const names = [...en.matchAll(/\{(\w+)\}/g)].map((m) => m[1]!);
    const source = en.split(/\{\w+\}/).map(escaped);
    const at = names.map((n) => (n === "n" ? "(\\d+)" : "(.+?)"));
    return { names, ar, fits: new RegExp(`^${source.map((s, i) => s + (at[i] ?? "")).join("")}$`, "is") };
  });

function sayOne(text: string): string | null {
  for (const { names, ar, fits } of known) {
    const m = fits.exec(text);
    // A reason can be another message. All else is a name or comes from elsewhere.
    if (m) return ar.replace(/\{(\w+)\}/g, (_, name: string) => {
      const v = m[names.indexOf(name) + 1] ?? "";
      return name === "why" ? apart(sayOne(v) ?? v) : name === "n" ? v : apart(v);
    });
  }
  return null;
}

/** An error, a reason or a note from the parts of the app that agents hear too, which speak
 *  English. What is not known stays as it is. Expects what went through `plain`. */
export function appSays(text: string): string {
  if (now === "en" || !text) return text;
  const say = (s: string) => {
    const whole = sayOne(s);
    if (whole !== null) return whole;
    const bare = s.replace(/\.$/, "");
    const said = bare === s ? null : sayOne(bare);
    return said === null ? null : `${said}.`;
  };
  const whole = say(text);
  if (whole !== null) return whole;
  // Several sentences, some of which may be known.
  const parts = text.split(/(?<=[.!?])\s+/);
  const said = parts.map(say);
  return parts.length > 1 && said.some((s) => s !== null) ? parts.map((p, i) => said[i] ?? apart(p)).join(" ") : text;
}
