import { afterEach, expect, test } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { allOf, appSays, count, listOf, rich, setLang, t } from "./i18n";
import { AR, NOUNS } from "./lang/ar";
import { SAYS } from "./lang/says";
import { looked, said } from "./moments";
import { plain } from "./text";

afterEach(() => setLang("en"));

/** What a translation has to keep: the places for values and the elements. */
const kept = (s: string) => [...new Set(s.match(/\{\w+\}|<\/?\w+>/g))].sort();
const bare = (s: string) => s.replace(/[\u2066-\u2069]/g, "");

test("translations keep the values and the elements", () => {
  for (const [en, ar] of [...Object.entries(AR), ...Object.entries(SAYS)]) {
    expect(kept(ar), en).toEqual(kept(en));
    expect(ar.trim(), en).not.toBe("");
  }
});

test("Arabic numbers choose their noun", () => {
  for (const [en, forms] of Object.entries(NOUNS)) expect(forms, en).toHaveLength(5);
  setLang("ar");
  const steps = [1, 2, 3, 11, 100, 0].map((n) => count(n, "step"));
  expect(new Set(steps).size).toBe(6);
  expect(steps.slice(2).map((s) => s.match(/\d+/)?.[0])).toEqual(["3", "11", "100", "0"]);
  setLang("en");
  expect([count(1, "step"), count(2, "step")]).toEqual(["1 step", "2 steps"]);
});

test("names stay apart from the Arabic around them", () => {
  const name = "Refund </b> {name}";
  const text = "Removed “{name}”.";
  expect(t(text, { name })).toBe(`Removed “${name}”.`);
  expect(listOf(["Ada", null, "", "Bo"])).toBe("Ada, Bo");
  setLang("ar");
  expect(t(text, { name })).toContain(`\u2068${name}\u2069`);
  expect(allOf(["Ada", "Bo"])).toBe("\u2068Ada\u2069 و\u2068Bo\u2069");
  // An element is only what the translation itself has.
  const shown = renderToStaticMarkup(rich("<b>Sending means “{no}”.</b> The agent does this instead.", { no: "<i>x</i>" }));
  expect(shown).toMatch(/^<b>.*&lt;i&gt;x&lt;\/i&gt;.*<\/b>/);
});

test("steps read like words in Arabic too", () => {
  setLang("ar");
  for (const s of ["navigate https://a.test/", 'click [abc1 button "Delete"]', 'type "x" into [qwe12 textbox "To [me]"]', 'wait "Done"', "sign in"])
    expect(bare(said(s)), s).toMatch(/^[\u0600-\u06ff]/);
  const reads = (s: string) => bare(said(s));
  expect(reads('check [a1 checkbox "Agree"] off')).toBe('إلغاء تحديد خانة الاختيار "Agree"');
  expect(reads("click [a1 button]")).toBe("النقر على الزر");
  expect(reads('press Control+a [a1 textbox "N"]')).toBe('الضغط على Control+a في الحقل "N"');
  expect(reads("press Enter [a1 textbox]")).toBe("الضغط على Enter في الحقل");
  expect(reads("press Enter")).toBe("الضغط على Enter");
  expect(reads('scroll down [a1 list "L"]')).toBe('التمرير إلى الأسفل في القائمة "L"');
  expect(reads("scroll down")).toBe("التمرير إلى الأسفل");
  expect(reads("type (hidden) into [a1 textbox]")).toBe("كتابة (مخفي) في الحقل");
  expect(said("you took over")).toContain("خطوة غير معروفة");
  expect(bare(looked('network (in tab t2) path "a.b"'))).toBe('قراءة البيانات التي حمّلتها الصفحة في علامة التبويب 2 في المسار "a.b"');
  expect(bare(looked('network path "a.b"'))).toBe('قراءة البيانات التي حمّلتها الصفحة في المسار "a.b"');
});

test("what the app says in English is translated, and nothing else", () => {
  setLang("ar");
  const settings = appSays("The settings could not be read, so the defaults apply: expected value");
  expect(bare(settings)).toMatch(/^تعذّرت قراءة الإعدادات.*expected value$/);
  expect(appSays("Your credit balance is too low")).toBe("Your credit balance is too low");
  setLang("en");
  expect(appSays("You ended it")).toBe("You ended it");
});

test("what a question is about is translated", () => {
  const files = import.meta.glob<string>("../../../airlock-core/src/*.rs", { query: "?raw", import: "default", eager: true });
  const rust = Object.values(files).join("\n");
  setLang("ar");
  const steps = [...rust.matchAll(/\baction: "([^"]+)"/g), ...rust.matchAll(/"(Press \w+)"/g)].map((m) => m[1]!);
  expect(steps).toContain("Press Enter");
  for (const s of steps) if (s !== "navigate") expect(appSays(s), s).not.toBe(s);
  for (const [, what] of rust.matchAll(/Kind::\w+ => "([a-z ]+)",/g)) expect(appSays(`the user declined ${what}`), what).not.toContain(what);
});

test("what is translated is still said by the app", () => {
  const files = import.meta.glob<string>("../../../*/src/**/*.rs", { query: "?raw", import: "default", eager: true });
  // As one line, the way the compiler joins them.
  const source = Object.values(files).join("\n").replace(/\\\r?\n\s*/g, "").replace(/\\"/g, '"').toLowerCase();
  expect(source.length).toBeGreaterThan(100_000);
  // The names of steps are shown with spaces.
  const words = source + source.replaceAll("_", " ");
  const gone = Object.keys(SAYS).filter((en) => !en.split(/\{\w+\}|\. /).every((p) => words.includes(p.trim().toLowerCase())));
  expect(gone).toEqual([]);
  expect(plain("a\u202eb")).not.toContain("\u202e");
});
