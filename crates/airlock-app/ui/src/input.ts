/** What the user does in a page they took over, in the terms the engine expects. */

export type UserInput =
  | {
      type: "mouse";
      event: "mousePressed" | "mouseReleased" | "mouseMoved";
      x: number;
      y: number;
      button: string;
      buttons: number;
      clicks: number;
      modifiers: number;
    }
  | { type: "wheel"; x: number; y: number; dx: number; dy: number }
  | {
      type: "key";
      down: boolean;
      key: string;
      code: string;
      keyCode: number;
      text: string | null;
      modifiers: number;
    }
  | { type: "text"; text: string }
  | { type: "navigate"; url: string }
  | { type: "back" | "forward" | "reload" }
  | { type: "switch-tab" | "close-tab"; tab: number }
  | { type: "dialog"; accept: boolean; text: string | null };

type Modified = { altKey: boolean; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean };
type KeyLike = Modified & {
  key: string;
  code: string;
  keyCode: number;
  isComposing: boolean;
  getModifierState(name: string): boolean;
};

export const modifiers = (e: Modified) =>
  (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.metaKey ? 4 : 0) | (e.shiftKey ? 8 : 0);

/** `null` when the key is not for the page: input methods and pasting arrive as text. */
export function keyInput(e: KeyLike, down: boolean): UserInput | null {
  if (e.isComposing || e.keyCode === 229 || e.key === "Dead" || e.key === "Process") return null;
  const altGr = e.getModifierState("AltGraph");
  const command = (e.ctrlKey || e.metaKey) && !altGr;
  if (command && e.key.toLowerCase() === "v") return null;
  const printable = [...e.key].length === 1;
  const text = e.key === "Enter" ? "\r" : printable && !command && (!e.altKey || altGr) ? e.key : null;
  return {
    type: "key",
    down,
    key: e.key,
    code: e.code,
    keyCode: e.keyCode,
    text: down ? text : null,
    modifiers: altGr ? modifiers(e) & 8 : modifiers(e),
  };
}

type Box = { left: number; top: number; width: number; height: number };

/** Position within the picture, as fractions. */
export function within(e: { clientX: number; clientY: number }, box: Box) {
  const part = (v: number, size: number) => Math.min(1, Math.max(0, size ? v / size : 0));
  return { x: part(e.clientX - box.left, box.width), y: part(e.clientY - box.top, box.height) };
}

/** Joins what may be joined: only the last of several moves matters, scrolling adds up. */
export function join(a: UserInput, b: UserInput): UserInput | null {
  if (a.type === "mouse" && b.type === "mouse" && a.event === "mouseMoved" && b.event === "mouseMoved")
    return b;
  if (a.type === "wheel" && b.type === "wheel") return { ...b, dx: a.dx + b.dx, dy: a.dy + b.dy };
  return null;
}

/** Sends input one at a time: calls that overlap could arrive in any order. */
export class Sender {
  private waiting: UserInput[] = [];
  private sending = false;

  constructor(
    private send: (i: UserInput) => Promise<void>,
    private failed: (e: unknown) => void,
  ) {}

  push(i: UserInput) {
    const last = this.waiting.at(-1);
    const joined = last && join(last, i);
    if (joined) this.waiting[this.waiting.length - 1] = joined;
    else this.waiting.push(i);
    void this.run();
  }

  private async run() {
    if (this.sending) return;
    this.sending = true;
    for (let i = this.waiting.shift(); i; i = this.waiting.shift()) {
      try {
        await this.send(i);
      } catch (e) {
        this.failed(e);
      }
    }
    this.sending = false;
  }
}
