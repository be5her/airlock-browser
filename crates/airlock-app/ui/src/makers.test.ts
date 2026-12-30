import { expect, test } from "vitest";
import type { Offered, Provider } from "./api";
import { spentOf, suggested, usual } from "./makers";

const model = (id: string, out?: number): Offered => ({ id, name: id, window: 1, output: 1, sees: true, price: out === undefined ? null : [1, out] });

test("the newest model at each price is suggested, and the middle one is the usual", () => {
  const all = [model("large-2", 40), model("mid-2", 20), model("mid-1", 20), model("small", 1)];
  expect(suggested(all)).toEqual(["large-2", "mid-2", "small"]);
  expect(usual(all, suggested(all))).toBe("mid-2");
});

test("without prices only a short list is taken as a whole", () => {
  expect(suggested([model("a"), model("b")])).toEqual(["a", "b"]);
  expect(suggested("abcdefgh".split("").map((id) => model(id)))).toEqual(["a"]);
  expect(usual([], [])).toBe(null);
});

test("only this month's costs are shown", () => {
  const now = new Date(2026, 11, 5).getTime();
  const p = (month: string, usd: number) => ({ spent: { month, usd, tokens: 1200 } }) as Provider;
  expect(spentOf(p("2026-12", 6.4), now)).toBe("This month about $6.40");
  expect(spentOf(p("2026-12", 0), now)).toBe("This month 1,200 tokens");
  expect(spentOf(p("2026-11", 6.4), now)).toBe("Not used this month");
});
