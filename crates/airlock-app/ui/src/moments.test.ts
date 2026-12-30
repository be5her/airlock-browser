import { expect, test } from "vitest";
import { type Entry, momentOf, moments, neighbour, said, select, wordsIn } from "./moments";

const entries: (Entry | null)[] = [
  { at: 1000, type: "act", steps: ["navigate https://a.test/"] },
  { at: 2000, type: "saw", text: "Hello Ada", failed: false },
  { at: 3000, type: "act", steps: ['click [abc1 button "Delete"]', "wait 5 ms"] },
  { at: 3100, type: "answered", id: "x", kind: "delete", outcome: "denied", lasting: false },
  { at: 3200, type: "saw", text: "DECLINED", failed: true },
  null,
  { at: 4000, type: "saw", text: "?", failed: true },
  { at: 5000, type: "closed", why: "done" },
];
const all = moments(entries);

test("what came of a step stays with it", () => {
  expect(all.map((m) => [m.entries.length, m.marks])).toEqual([
    [2, []],
    // That it failed then is no news.
    [3, ["refused"]],
    [1, ["damaged"]],
    [1, ["failed"]],
    [1, []],
  ]);
  expect(all[1]?.title).toBe('Click button "Delete" and 1 more');
  expect(moments([])).toEqual([]);
});

test("a question that got its answer is not open any more", () => {
  const asked = (outcome: "allowed" | "unanswered", kind: "handoff" | "send") =>
    moments([
      { at: 1, type: "asked", id: "x", kind, action: "", host: "", inside: null, message: null, page: { label: "", fields: [], context: "" }, files: [] },
      { at: 2, type: "answered", id: "x", kind, outcome, lasting: false },
    ])[0]?.marks;
  expect(asked("allowed", "send")).toEqual(["allowed"]);
  expect(asked("allowed", "handoff")).toEqual(["helped"]);
  expect(asked("unanswered", "send")).toEqual(["unanswered"]);
});

test("steps read like words, and none like our own", () => {
  expect(said("navigate https://a.test/")).toBe("Go to https://a.test/");
  expect(said('type "x" into [qwe12 textbox "To [me]"]')).toBe('Type "x" into textbox "To [me]"');
  expect(said('wait "Done"')).toBe('Wait for "Done"');
  expect(said("sign in")).toBe("Sign in with the stored login");
  // The agent chose this word.
  expect(said("you took over")).toBe("Unknown step “you took over”");
});

test("moments can be filtered, searched and stepped through", () => {
  expect(select(all, "", [])).toEqual([0, 1, 2, 3, 4]);
  expect(select(all, "marked", [])).toEqual([1, 2, 3]);
  expect(select(all, "questions", [])).toEqual([1]);
  expect(select(all, "", ["ada", "hello"])).toEqual([0]);
  expect(select(all, "trouble", ["ada"])).toEqual([]);
  expect(wordsIn(all[0]!, ["ada", "nowhere"])).toEqual(["ada"]);
  expect([neighbour([1, 3], 1, 1), neighbour([1, 3], 2, -1), neighbour([1, 3], 3, 1)]).toEqual([3, 1, undefined]);
  expect([0, 1, 4, 7].map((e) => momentOf(all, e))).toEqual([0, 0, 1, 4]);
});
