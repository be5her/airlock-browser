import { expect, test } from "vitest";
import type { Account, Head, Providers } from "./api";
import { address, again, EMPTY, mention, modelOf, orderOf, suggest } from "./draft";

const account = (alias: string, ...sites: string[]): Account => ({ alias, home: `https://${sites[0]}/`, sites, created: 0, saved: 1, guard: "sensitive", login: null });
const providers = {
  list: [
    { id: "p1", name: "One", models: [{ id: "a", name: "A" }, { id: "b", name: "B" }] },
    { id: "p2", name: "Two", models: [{ id: "c", name: "C" }] },
  ],
  model: { provider: "p1", model: "b" }, fallback: null,
} as unknown as Providers;

test("a task gets the chosen model, or the usual one if that is gone", () => {
  expect(modelOf(providers, { provider: "p2", model: "c" })?.name).toBe("C");
  expect(modelOf(providers, { provider: "p2", model: "gone" })?.name).toBe("B");
  expect(modelOf({ ...providers, model: null }, null)?.name).toBe("A");
  expect(modelOf({ ...providers, list: [] }, null)).toBe(null);
});

test("an account is offered after an @, but not inside a mail address", () => {
  expect(mention("Ask @sh now", 7)).toEqual({ from: 4, word: "sh" });
  expect(mention("Write to ada@shop", 17)).toBe(null);
  expect(mention("@", 1)).toEqual({ from: 0, word: "" });
});

test("an account is only suggested when the text means one of them", () => {
  const all = [account("github-work", "github.com"), account("shop", "shop.test"), account("invoices", "books.test")];
  expect(suggest("Look at GitHub, please", all)).toMatchObject({ account: { alias: "github-work" }, word: "GitHub" });
  // Too common a word to mean the account.
  expect(suggest("Find a shop for shoes", all)).toBe(null);
  expect(suggest("Buy at shop.test", all)?.account.alias).toBe("shop");
  expect(suggest("Bring the invoices from github", all)).toBe(null);
});

test("a start page is typed the way people type it", () => {
  expect(address("shop.test/x")).toBe("https://shop.test/x");
  expect(address("http://localhost:3000")).toBe("http://localhost:3000/");
  expect([address("file:///etc/passwd"), address("javascript:alert(1)"), address("two words"), address("")]).toEqual([null, null, null, null]);
  expect(orderOf({ ...EMPTY, text: " Go ", url: " " }, { provider: "p", model: "m" })).toMatchObject({ text: "Go", url: null });
});

test("tasks that were done often come first, each of them once", () => {
  const head = (name: string, changed: number, account: string | null = null) => ({ name, changed, order: { account } }) as Head;
  const all = again([head("Mail", 9), head("Paper", 8), head("paper", 7), head("Paper", 6, "shop")]);
  expect(all.map((a) => [a.head.name, a.head.changed, a.times])).toEqual([["Paper", 8, 2], ["Mail", 9, 1], ["Paper", 6, 1]]);
});
