import { count, locale, type Noun, t, type Text } from "./i18n";

export { count };

/**
 * Text from pages and agents, without the characters that reorder or hide what stands
 * around them.
 */
export const plain = (s: string) =>
  s.replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u2028-\u202e\u2060-\u206f\u3164\ufe00-\ufe0f\ufeff\uffa0]/g, "");

export function ago(seconds: number) {
  if (seconds < 60) return t("just now");
  const units: [number, Noun, string][] = [[86400, "day ago", "days ago"], [3600, "hour ago", "hours ago"], [60, "minute ago", "minutes ago"]];
  const [size, one, many] = units.find(([s]) => seconds >= s)!;
  return count(Math.floor(seconds / size), one, many);
}

export const since = (unix: number) => ago(Date.now() / 1000 - unix);

/** Midnight before `ms`, or `days` away from it. */
export function midnight(ms: number, days = 0) {
  const d = new Date(ms);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + days).getTime();
}

/** Today, Yesterday, or the date. */
export function dayName(ms: number, now = Date.now()) {
  const day = midnight(ms);
  if (day === midnight(now)) return t("Today");
  if (day === midnight(now, -1)) return t("Yesterday");
  const year = new Date(ms).getFullYear() === new Date(now).getFullYear() ? undefined : "numeric";
  return new Date(ms).toLocaleDateString(locale(), { weekday: "long", day: "numeric", month: "long", year });
}

/** The same in few words, for lists: `today`, `yesterday`, or such as `Dec 5`. */
export function shortDay(ms: number, now = Date.now()) {
  const day = midnight(ms);
  if (day === midnight(now)) return t("today");
  if (day === midnight(now, -1)) return t("yesterday");
  const year = new Date(ms).getFullYear() === new Date(now).getFullYear() ? undefined : "numeric";
  return new Date(ms).toLocaleDateString(locale(), { day: "numeric", month: "short", year });
}

const two = (n: number) => String(n).padStart(2, "0");

/** Time of day, such as 14:05 or 14:05:09. */
export function timeOf(ms: number, seconds = false) {
  const d = new Date(ms);
  return `${two(d.getHours())}:${two(d.getMinutes())}${seconds ? `:${two(d.getSeconds())}` : ""}`;
}

/** The date as a date field has it. */
export function isoDay(ms: number) {
  const d = new Date(ms);
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

export function lasted(ms: number) {
  const s = Math.round(ms / 1000);
  if (s < 60) return t("under a minute");
  const m = Math.round(s / 60);
  return m < 60 ? t("{m} min", { m }) : t("{h} h {m} min", { h: Math.floor(m / 60), m: m % 60 });
}

/** Cuts text into pieces, every second of which is one of `words`. */
export function pieces(text: string, words: string[]): string[] {
  const any = words.filter(Boolean).map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  return any.length ? text.split(new RegExp(`(${any.join("|")})`, "gi")) : [text];
}

export const searchWords = (query: string) => query.toLowerCase().split(/\s+/).filter(Boolean);

export function size(bytes: number) {
  if (bytes < 1000) return count(bytes, "byte");
  const units: Text[] = ["{n} KB", "{n} MB", "{n} GB"];
  let n = bytes / 1000;
  while (n >= 1000 && units.length > 1) {
    n /= 1000;
    units.shift();
  }
  return t(units[0]!, { n: n < 10 ? n.toFixed(1) : Math.round(n) });
}

export const hostOf = (url: string) => {
  try {
    return new URL(url).host || url;
  } catch {
    return url;
  }
};

export const words = (s: string) => s.split(/[\s,;]+/).filter(Boolean);
