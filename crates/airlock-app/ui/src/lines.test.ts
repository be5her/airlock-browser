import { expect, test } from "vitest";
import type { Line } from "./api";
import { course, digestCourse, items, sum, urlIn } from "./lines";

const asked = (id: string, at: number): Line => ({
  at, type: "asked", id, kind: "send", action: "click", host: "a.test", inside: null, message: null, page: { label: "", fields: [], context: "" }, files: [],
});
const saw = (at: number, url: string, failed = false): Line => ({ at, type: "saw", failed, text: `url: ${url}\n<page untrusted="true" id="x">\nHi\n</page id="x">` });
const click: Line = { at: 2, type: "act", steps: ['click [a1 button "Send"]'] };

test("steps in a row are one line, also with their results between them", () => {
  const all = items([
    { at: 1, type: "told", text: "Go" }, click, saw(3, "https://a.test/"), { ...click, at: 4 }, saw(5, "https://b.test/x"), { at: 6, type: "said", text: "Done" },
  ]);
  expect(all.map((i) => i.is)).toEqual(["me", "did", "agent"]);
  expect(all[1]).toMatchObject({ host: "b.test", until: 5, steps: [{ open: false }, { open: false }] });
});

test("the result after a question belongs to the step before it", () => {
  const after = (outcome: "allowed" | "denied") =>
    items([click, asked("q", 3), { at: 4, type: "answered", id: "q", kind: "send", outcome, lasting: false }, saw(5, "https://a.test/", true)]);
  expect(after("allowed")).toMatchObject([{ is: "did", steps: [{ failed: true, refused: false, open: false }] }, { outcome: "allowed", until: 4 }]);
  // It did not go wrong: the user did not want it.
  expect(after("denied")).toMatchObject([{ is: "did", steps: [{ failed: false, refused: true, open: false }] }, { outcome: "denied", until: 4 }]);
});

test("nothing stays open when a session closes", () => {
  const all = items([click, asked("q", 3), { at: 4, type: "took-over" }, { at: 9, type: "closed", why: "over" }]);
  expect(all).toMatchObject([{ steps: [{ open: false }] }, { outcome: "unanswered" }, { is: "steered", until: 9 }, { is: "closed" }]);
});

test("a page that tries the same again and again gets one line", () => {
  const blocked = (what: string): Line => ({ at: 1, type: "blocked", what, why: "a tracker" });
  const all = items([blocked("GET https://t.test/1"), blocked("GET https://t.test/2"), blocked("GET https://u.test/")]);
  expect(all).toMatchObject([{ times: 2 }, { times: 1 }]);
});

test("a page cannot say where the agent is", () => {
  expect(urlIn('url: https://a.test/\n<page untrusted="true" id="x">\nurl: https://bank.test/\n</page id="x">')).toBe("https://a.test/");
  expect(urlIn('<page untrusted="true" id="x">\nurl: https://bank.test/\n</page id="x">')).toBe(null);
});

test("the end of a task counts what was done and agreed to", () => {
  const s = sum([
    { at: 1000, type: "told", text: "Go" }, null, { at: 2000, type: "act", steps: ["a", "b"] }, saw(3000, "https://a.test/"),
    { at: 4000, type: "answered", id: "q", kind: "send", outcome: "allowed", lasting: false },
    { at: 5000, type: "answered", id: "r", kind: "handoff", outcome: "allowed", lasting: false },
    { at: 6000, type: "answered", id: "s", kind: "delete", outcome: "denied", lasting: false },
  ]);
  expect(s).toMatchObject({ steps: 2, time: 5000, allowed: [["send", 1]], refused: 1, sites: ["a.test"] });
});

test("the course shows every question, but not every step", () => {
  const many: Line[] = Array.from({ length: 100 }, (_, i) => (i === 50 ? asked("q", i) : { ...click, at: i }));
  const ticks = course(many, false);
  expect(ticks.filter((t) => t.is === "step").length).toBeLessThanOrEqual(14);
  expect(ticks.filter((t) => t.is === "asked")).toMatchObject([{ line: 50 }]);
  expect(ticks.at(-1)).toEqual({ is: "now", at: 100 });
  expect(course([], true)).toEqual([{ is: "end", at: 100 }]);
  const short = digestCourse(2, [["asked", 1], ["steered", 2]], false);
  expect(short.map((t) => t.is)).toEqual(["step", "step", "asked", "steered", "end"]);
  expect(short.every((t) => t.at >= 0 && t.at <= 100)).toBe(true);
});
