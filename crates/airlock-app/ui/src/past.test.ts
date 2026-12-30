import { expect, test } from "vitest";
import type { Digest, PastSession } from "./api";
import { ALL_SESSIONS, allSites, byDay, facts, type HistoryFilters, listed, passes, span } from "./past";

const at = (d: number, h: number, m = 0) => new Date(2026, 11, d, h, m).getTime();
const now = at(29, 12);

const session = (name: string, start: number, more: Partial<PastSession> = {}): PastSession => ({
  name, at: start / 1000, open: false, session: name, account: "work", copy: false, goal: "", url: null, agent: null, task: null, ...more,
});
const digest = (more: Partial<Digest> = {}): Digest => ({
  name: "a", health: { state: "whole" }, until: 0, steps: 1, sites: [], kinds: [], asked: 0, allowed: 0, refused: 0,
  unanswered: 0, help: 0, stopped: 0, failed: 0, tookOver: 0, course: [], login: null, ...more,
});
const fits = (p: PastSession, d: Digest | undefined, f: Partial<HistoryFilters>) => passes(p, d, { ...ALL_SESSIONS, ...f }, now);

test("days begin at midnight here, and a session belongs to all it was open on", () => {
  const evening = session("a", at(28, 23, 50));
  const past = digest({ until: at(29, 0, 10) });
  expect(fits(evening, past, { when: "yesterday" })).toBe(true);
  expect(fits(evening, past, { when: "today" })).toBe(true);
  expect(fits(evening, digest({ until: at(28, 23, 59) }), { when: "today" })).toBe(false);
  expect(fits(evening, past, { when: "2026-12-28" })).toBe(true);
  expect(fits(evening, past, { when: "2026-12-27" })).toBe(false);
  expect(fits({ ...evening, open: true }, undefined, { when: "today" })).toBe(true);
  expect(fits(session("b", at(23, 0)), past, { when: "week" })).toBe(true);
  expect(fits(session("b", at(22, 23)), digest(), { when: "week" })).toBe(false);
  expect(span("nonsense", now)).toEqual([0, Infinity]);
});

test("what is not known yet is neither in nor out", () => {
  const p = session("a", at(28, 9));
  expect(fits(p, undefined, { what: "refused" })).toBe(null);
  expect(fits(p, undefined, { site: "a.test" })).toBe(null);
  expect(fits(p, undefined, { what: "refused", account: "is:other" })).toBe(false);
  expect(fits(p, digest({ refused: 1, sites: ["a.test"] }), { what: "refused", site: "a.test" })).toBe(true);
  expect(fits(p, digest({ kinds: ["payment"] }), { kind: "payment" })).toBe(true);
  expect(fits(p, digest({ kinds: ["payment"] }), { kind: "send" })).toBe(false);
  expect(fits(p, digest({ health: { state: "altered", why: "" } }), { what: "damaged" })).toBe(true);
});

test("sessions of the app and of agents from outside can be told apart", () => {
  const [here, outside] = [session("a", now, { task: "t1" }), session("b", now, { agent: "Claude Code" })];
  expect([fits(here, undefined, { from: "here" }), fits(outside, undefined, { from: "here" })]).toEqual([true, false]);
  expect([fits(here, undefined, { from: "outside" }), fits(outside, undefined, { from: "outside" })]).toEqual([false, true]);
});

test("an account may be called none", () => {
  const none = session("a", now, { account: null });
  expect(fits(none, undefined, { account: "none" })).toBe(true);
  expect(fits(none, undefined, { account: "is:none" })).toBe(false);
  expect(fits(session("a", now, { account: "none" }), undefined, { account: "is:none" })).toBe(true);
});

test("the list is searched at once in what it shows", () => {
  const p = session("a", now, { goal: "Tidy up INVOICES", url: "https://shop.test:8443/x" });
  expect(listed(p, undefined, "invoices work shop.test")).toBe(true);
  expect(listed(p, undefined, "invoices play")).toBe(false);
  expect(listed(p, digest({ sites: ["pay.test"] }), "pay.test")).toBe(true);
  expect(listed(p, undefined, "paper", "Order printer paper")).toBe(true);
});

test("sessions are grouped by day, sites sorted by use", () => {
  const all = [session("a", at(29, 9)), session("b", at(28, 23)), session("c", at(28, 1)), session("d", at(1, 1))];
  expect(byDay(all, now).map((g) => [g.day, g.sessions.length])).toEqual([["Today", 1], ["Yesterday", 2], ["Tuesday, December 1", 1]]);
  expect(allSites([digest({ sites: ["b", "a"] }), digest({ sites: ["c", "a"] })])).toEqual(["a", "b", "c"]);
});

test("facts say who did what, and nothing that did not happen", () => {
  expect(facts(digest())).toEqual([]);
  expect(facts(digest({ allowed: 2, stopped: 1, failed: 1 })).map((f) => f.text)).toEqual(["Allowed 2", "Airlock stopped 1", "1 step failed"]);
});
