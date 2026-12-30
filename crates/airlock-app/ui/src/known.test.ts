import { expect, test } from "vitest";
import type { Account, Digest, PastSession, Session } from "./api";
import { ALL_ACCOUNTS, know, pick } from "./known";

const account = (alias: string, more: Partial<Account> = {}): Account => ({
  alias, home: `https://${alias}.test/`, sites: [`${alias}.test`], created: 100, saved: 1000, guard: "sensitive", login: null, ...more,
});
const past = (name: string, at: number, more: Partial<PastSession> = {}): PastSession => ({
  name, at, open: false, session: name, account: "a", copy: false, goal: "", url: null, agent: null, task: null, ...more,
});
const digest = (name: string, until: number, login: boolean | null): [string, Digest] => [
  name,
  { name, until: until * 1000, login, health: { state: "whole" }, steps: 0, sites: [], kinds: [], asked: 0, allowed: 0, refused: 0, unanswered: 0, help: 0, stopped: 0, failed: 0, tookOver: 0, course: [] },
];
const session = (account: string, copy: boolean) => ({ id: `${account}${copy}`, account, copy }) as Session;

test("a login has expired until a newer one is saved", () => {
  const state = (saved: number | null, login: boolean | null, sessions: Session[] = []) =>
    know(account("a", { saved }), sessions, [past("copy", 995, { copy: true }), past("x", 990)], new Map([digest("x", 1000, login)])).state;
  expect(state(1000, false)).toBe("expired");
  expect(state(1001, false)).toBe("ready");
  expect(state(1000, null)).toBe("ready");
  expect(state(null, false)).toBe("signed-out");
  expect(state(1000, false, [session("a", false)])).toBe("in-use");
  // A copy leaves the account free.
  expect(state(1000, true, [session("a", true)])).toBe("ready");
});

test("sessions of an earlier account of the same name do not count", () => {
  const k = know(account("a", { created: 500 }), [], [past("new", 600), past("old", 400)], new Map([digest("new", 700, null)]));
  expect([k.past.length, k.used]).toEqual([1, 700]);
  expect(know(account("b"), [], [past("x", 600)], new Map()).used).toBe(null);
});

test("accounts can be found, filtered and put in order", () => {
  const all = [
    account("Shop10"), account("shop2", { guard: "read-only" }), account("mail", { saved: null, sites: ["mail.test", "SSO.example"] }),
  ].map((a) => know(a, [session("shop2", false)], [past("x", 600, { account: "Shop10" })], new Map()));
  const names = (f: object) => pick(all, { ...ALL_ACCOUNTS, ...f }).map((k) => k.a.alias);
  expect(names({})).toEqual(["mail", "shop2", "Shop10"]);
  expect(names({ order: "used" })).toEqual(["Shop10", "mail", "shop2"]);
  expect(names({ query: "SHOP test" })).toEqual(["shop2", "Shop10"]);
  expect(names({ query: "sso" })).toEqual(["mail"]);
  expect(names({ state: "needs-you" })).toEqual(["mail"]);
  expect(names({ state: "in-use" })).toEqual(["shop2"]);
  expect(names({ state: "unused" })).toEqual(["mail"]);
  expect(names({ guard: "read-only" })).toEqual(["shop2"]);
});
