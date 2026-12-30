import { expect, test } from "vitest";
import type { Pending, Session, Status, TaskState } from "./api";
import { firstWords, fit, keepSites, mark, providerWarning, runs } from "./runs";

const session = (id: string, more: Partial<Session> = {}): Session => ({
  id, started: 1000, account: null, copy: false, goal: "", paused: false, agent: null, task: null, guard: "sensitive",
  tabs: [{ id: 1, url: "https://shop.test/x", active: true }], user: false, busy: true, idleSeconds: 0, dialog: null, wantsFile: false, ...more,
});
const task = (id: string, state: TaskState, more: Partial<Status> = {}): Status => ({
  id, created: 1, changed: 1, name: `Task ${id}`, short: id, model: "m", state, usage: { input: 0, cached: 0, written: 0, output: 0 }, cost: null,
  live: true, paused: false, phase: "acting", session: `s-${id}`, waiting: [], retry: null,
  order: { text: "", account: null, copy: false, guard: "sensitive", model: { provider: "p", model: "m" }, url: null, files: [] }, ...more,
});
const halted = (id: string) =>
  task(id, { is: "stopped", halt: { why: "provider", provider: "p", name: "P", trouble: { kind: "limit", status: 429, said: "", after: null } } });
const asks = (session: string) => ({ id: 1, session }) as Pending;
const states = (s: Session[], t: Status[], q: Pending[] = []) => runs(s, t, q, () => undefined).map((r) => [r.key, r.state, r.says]);

test("a task and its session are one run, and the order never changes", () => {
  const all = runs(
    [session("s-a", { task: "a", started: 9000 }), session("out", { goal: "Look at the orders", started: 2000 })],
    [task("a", { is: "working" }, { created: 3 })], [], () => undefined,
  );
  expect(all.map((r) => [r.key, r.name])).toEqual([["s:out", "Look at the orders"], ["t:a", "Task a"]]);
});

test("a question is what the user sees first, unless they steer", () => {
  expect(states([session("s-a", { task: "a" })], [task("a", { is: "working" })], [asks("s-a")])).toEqual([["t:a", "ask", "asks you"]]);
  expect(states([session("s-a", { task: "a", user: true })], [task("a", { is: "working" })], [asks("s-a")])).toEqual([["t:a", "you", "you steer"]]);
  expect(states([session("out")], [], [asks("out")])).toEqual([["s:out", "ask", "asks you"]]);
});

test("a finished task keeps the letters of its site", () => {
  const known = new Map<string, string>();
  const now = (s: Session[], state: TaskState) => keepSites(runs(s, [task("a", state)], [], () => undefined), known)[0]!.site;
  expect(now([session("s-a", { task: "a" })], { is: "working" })).toBe("shop.test");
  expect(now([], { is: "finished" })).toBe("shop.test");
});

test("an agent that thinks for a moment is not idle", () => {
  expect(states([session("a", { busy: false, idleSeconds: 59 })], [])[0]![1]).toBe("work");
  expect(states([session("a", { busy: false, idleSeconds: 200 })], [])[0]).toEqual(["s:a", "idle", "idle 3 min"]);
});

test("what needs the user keeps its place when there is no room for all", () => {
  const all = runs([session("s-c", { task: "c" })], [
    task("a", { is: "idle" }), task("b", { is: "working" }), task("c", { is: "working" }), halted("d"), task("e", { is: "finished" }),
  ], [asks("s-c")], () => undefined);
  const names = (r: ReturnType<typeof fit>) => r.map((l) => l.map((x) => x.short));
  expect(names(fit(all, 5, 4, null))).toEqual([["a", "b", "c", "d", "e"], []]);
  expect(names(fit(all, 4, 3, null))).toEqual([["b", "c", "d"], ["a", "e"]]);
  expect(names(fit(all, 4, 3, "t:e"))).toEqual([["c", "d", "e"], ["a", "b"]]);
});

test("a provider that fails is named, and what it has stopped is counted", () => {
  const trouble = { p: { kind: "key-refused", status: 401, said: "", after: null } } as const;
  const names = new Map([["p", "Anthropic"]]);
  expect(providerWarning({}, names, [])).toBe(null);
  expect(providerWarning(trouble, names, [task("a", { is: "working" })])).toEqual({ stopped: 0, lines: ["Anthropic: key refused"] });
  expect(providerWarning(trouble, names, [halted("a")])).toEqual({ stopped: 1, lines: ["Anthropic: key refused", "1 task stopped"] });
});

test("the goal of an agent is cut between words", () => {
  expect(firstWords("Look  at\nthe orders", 60)).toBe("Look at the orders");
  expect(firstWords("Look at the orders of today", 16)).toBe("Look at the…");
  expect(firstWords("https://a.test/a-very-long-address", 12)).toBe("https://a.te…");
});

test("a site has two letters and always the same colour", () => {
  expect(mark("www.shop.co.uk")[0]).toBe("Sh");
  expect(mark("localhost:8080")[0]).toBe("Lo");
  expect(mark("mail.shop.test")).toEqual(mark("shop.test"));
  expect(mark("")[0]).toBe("··");
});
