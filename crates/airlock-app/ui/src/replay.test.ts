import { expect, test } from "vitest";
import { clock, type Entry, moments } from "./replay";

test("what came of a step stays with it", () => {
  const entries: (Entry | null)[] = [
    { at: 1000, type: "act", steps: ["navigate https://a.test/"] },
    { at: 2000, type: "saw", text: "Hello", failed: false },
    { at: 3000, type: "act", steps: ["click [a1 button \"Delete\"]", "wait"] },
    { at: 3100, type: "answered", id: "x", kind: "delete", outcome: "denied", lasting: false },
    { at: 3200, type: "saw", text: "DECLINED", failed: true },
    null,
    { at: 4000, type: "saw", text: "?", failed: false },
    { at: 5000, type: "closed", why: "done" },
  ];
  const all = moments(entries);
  expect(all.map((m) => [m.entries.length, m.mark])).toEqual([
    [2, null],
    [3, "stopped"],
    [1, "damaged"],
    [1, null],
    [1, null],
  ]);
  expect(all[1]?.title).toBe("click [a1 button \"Delete\"] and 1 more");
  expect(moments([])).toEqual([]);
});

test("times read like a clock", () => {
  expect([0, 65_000, 3_725_000].map(clock)).toEqual(["0:00", "1:05", "1:02:05"]);
});
