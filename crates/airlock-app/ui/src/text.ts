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
