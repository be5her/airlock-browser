import { expect, test } from "vitest";
import { plain } from "./text";

test("nothing invisible is left in what pages say", () => {
  const hidden = "\u202e\u200b\u034f\u115f\u1160\u3164\uffa0\u2028\u2029\u2066\ufe0f\u00ad\u0007";
  expect(plain(`Pay${hidden} $5`)).toBe("Pay $5");
  expect(plain("Zoë 日本語 שלום\n2")).toBe("Zoë 日本語 שלום\n2");
});
