/**
 * Text from pages and agents, without the characters that reorder or hide what stands
 * around them.
 */
export const plain = (s: string) =>
  s.replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u2028-\u202e\u2060-\u206f\u3164\ufe00-\ufe0f\ufeff\uffa0]/g, "");

export function ago(seconds: number) {
  if (seconds < 60) return "just now";
  const units: [number, string][] = [[86400, "day"], [3600, "hour"], [60, "minute"]];
  const [size, name] = units.find(([s]) => seconds >= s)!;
  const n = Math.floor(seconds / size);
  return `${n} ${name}${n === 1 ? "" : "s"} ago`;
}

export const since = (unix: number) => ago(Date.now() / 1000 - unix);

/** Such as "1 step" or "3 steps". */
export const count = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** Midnight before `ms`, or `days` away from it. */
export function midnight(ms: number, days = 0) {
  const d = new Date(ms);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + days).getTime();
}

/** Today, Yesterday, or the date. */
export function dayName(ms: number, now = Date.now()) {
  const day = midnight(ms);
  if (day === midnight(now)) return "Today";
  if (day === midnight(now, -1)) return "Yesterday";
  const year = new Date(ms).getFullYear() === new Date(now).getFullYear() ? undefined : "numeric";
  return new Date(ms).toLocaleDateString("en", { weekday: "long", day: "numeric", month: "long", year });
}

/** The same in few words, for lists: `today`, `yesterday`, or such as `Dec 5`. */
export function shortDay(ms: number, now = Date.now()) {
  const day = midnight(ms);
  if (day === midnight(now)) return "today";
  if (day === midnight(now, -1)) return "yesterday";
  const year = new Date(ms).getFullYear() === new Date(now).getFullYear() ? undefined : "numeric";
  return new Date(ms).toLocaleDateString("en", { day: "numeric", month: "short", year });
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
  if (s < 60) return "under a minute";
  const m = Math.round(s / 60);
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

/** Cuts text into pieces, every second of which is one of `words`. */
export function pieces(text: string, words: string[]): string[] {
  const any = words.filter(Boolean).map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  return any.length ? text.split(new RegExp(`(${any.join("|")})`, "gi")) : [text];
}

export const searchWords = (query: string) => query.toLowerCase().split(/\s+/).filter(Boolean);

export function size(bytes: number) {
  if (bytes < 1000) return `${bytes} bytes`;
  const units = ["KB", "MB", "GB"];
  let n = bytes / 1000;
  while (n >= 1000 && units.length > 1) {
    n /= 1000;
    units.shift();
  }
  return `${n < 10 ? n.toFixed(1) : Math.round(n)} ${units[0]}`;
}

export const hostOf = (url: string) => {
  try {
    return new URL(url).host || url;
  } catch {
    return url;
  }
};

export const words = (s: string) => s.split(/[\s,;]+/).filter(Boolean);
