import { expect, test } from "vitest";
import { dayName, lasted, midnight, pieces, plain, shortDay } from "./text";

test("nothing invisible is left in what pages say", () => {
  const hidden = "\u202e\u200b\u034f\u115f\u1160\u3164\uffa0\u2028\u2029\u2066\ufe0f\u00ad\u0007";
  expect(plain(`Pay${hidden} $5`)).toBe("Pay $5");
  expect(plain("Zoë 日本語 שלום\n2")).toBe("Zoë 日本語 שלום\n2");
});

test("what was looked for is cut out, whatever signs it has", () => {
  expect(pieces("Pay $5.00 (now)", ["$5.00", "(NOW)"])).toEqual(["Pay ", "$5.00", " ", "(now)", ""]);
  expect(pieces("a.c abc", ["a.c"])).toEqual(["", "a.c", " abc"]);
  expect(pieces("abc", [])).toEqual(["abc"]);
});

test("days are named as people do", () => {
  const now = new Date(2026, 0, 1, 0, 5).getTime();
  expect(dayName(now, now)).toBe("Today");
  expect(dayName(now - 10 * 60_000, now)).toBe("Yesterday");
  expect(dayName(new Date(2025, 11, 30).getTime(), now)).toBe("Tuesday, December 30, 2025");
  expect([now, now - 10 * 60_000, now - 3 * 86_400_000].map((t) => shortDay(t, now))).toEqual(["today", "yesterday", "Dec 29, 2025"]);
  expect(midnight(now, -1)).toBe(new Date(2025, 11, 31).getTime());
  expect([20_000, 90_000, 5_400_000].map(lasted)).toEqual(["under a minute", "2 min", "1 h 30 min"]);
});
