import { expect, test } from "vitest";
import { keyInput, Sender, type UserInput, within } from "./input";

const key = (key: string, more: object = {}, altGr = false) => ({
  key,
  code: "",
  keyCode: 65,
  isComposing: false,
  altKey: false,
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  getModifierState: () => altGr,
  ...more,
});

test("keys carry the text they type, shortcuts none", () => {
  expect(keyInput(key("a"), true)).toMatchObject({ text: "a", modifiers: 0 });
  expect(keyInput(key("A", { shiftKey: true }), true)).toMatchObject({ text: "A", modifiers: 8 });
  expect(keyInput(key("a"), false)).toMatchObject({ text: null });
  expect(keyInput(key("Enter"), true)).toMatchObject({ text: "\r" });
  expect(keyInput(key("Tab"), true)).toMatchObject({ text: null });
  expect(keyInput(key("a", { ctrlKey: true }), true)).toMatchObject({ text: null, modifiers: 2 });
  // AltGr reports itself as Ctrl+Alt.
  const at = keyInput(key("@", { ctrlKey: true, altKey: true }, true), true);
  expect(at).toMatchObject({ text: "@", modifiers: 0 });
});

test("input methods and pasting are left to text", () => {
  expect(keyInput(key("a", { isComposing: true }), true)).toBeNull();
  expect(keyInput(key("Process", { keyCode: 229 }), true)).toBeNull();
  expect(keyInput(key("v", { ctrlKey: true }), true)).toBeNull();
});

test("positions stay inside the picture", () => {
  const box = { left: 10, top: 20, width: 100, height: 50 };
  expect(within({ clientX: 60, clientY: 45 }, box)).toEqual({ x: 0.5, y: 0.5 });
  expect(within({ clientX: 0, clientY: 900 }, box)).toEqual({ x: 0, y: 1 });
});

test("input is sent in order, with moves and scrolling joined", async () => {
  const sent: UserInput[] = [];
  let failures = 0;
  const s = new Sender(
    async (i) => {
      await new Promise((r) => setTimeout(r, 1));
      sent.push(i);
      if (i.type === "text") throw new Error("gone");
    },
    () => failures++,
  );
  const mouse = (event: "mouseMoved" | "mousePressed", x: number): UserInput => ({
    type: "mouse", event, x, y: 0, button: "left", buttons: 0, clicks: 1, modifiers: 0,
  });
  s.push({ type: "text", text: "first" });
  for (const x of [0.1, 0.2, 0.3]) s.push(mouse("mouseMoved", x));
  s.push(mouse("mousePressed", 0.3));
  s.push({ type: "wheel", x: 0, y: 0, dx: 0, dy: 5 });
  s.push({ type: "wheel", x: 0, y: 0, dx: 1, dy: 5 });
  await new Promise((r) => setTimeout(r, 100));
  expect(sent).toEqual([
    { type: "text", text: "first" },
    mouse("mouseMoved", 0.3),
    mouse("mousePressed", 0.3),
    { type: "wheel", x: 0, y: 0, dx: 1, dy: 10 },
  ]);
  expect(failures).toBe(1);
});
