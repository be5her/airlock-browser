import type { Kind } from "./api";
import type { IconName } from "./icons";
import { count, plain } from "./text";

interface About {
  icon: IconName;
  /** Above the question. */
  name: string;
  /** What Airlock knows, and nothing the page said. */
  head: (host: string, files: number) => string;
  /** For what the user should know before they agree. */
  note?: string;
  /** Such as "a payment". */
  noun: string;
  /** Such as "1 payment" or "2 payments". */
  one: string;
  many?: string;
  /** What it wanted to do, for the history. */
  wants: string;
  /** If the user can agree to all at once: the button, and the word for it. The engine knows no others either. */
  all?: [button: string, word: string];
}

export const KINDS: Record<Kind, About> = {
  payment: { icon: "pay", name: "Pay or order", head: (h) => `Pay at ${h}?`, noun: "a payment", one: "payment", wants: "pay or order" },
  delete: {
    icon: "del", name: "Delete", head: (h) => `Delete at ${h}?`, noun: "deleting", one: "delete", wants: "delete something",
    all: ["Allow every delete", "deleting"],
  },
  send: {
    icon: "send", name: "Send or publish", head: (h) => `Send at ${h}?`, noun: "sending", one: "message or post", many: "messages or posts",
    wants: "send or publish something", all: ["Allow every send", "sending and publishing"],
  },
  security: {
    icon: "shield", name: "Change security", head: (h) => `Change security at ${h}?`, noun: "a security change", one: "security change",
    wants: "change security or access",
    note: "This can change how the account is protected or who can get in, such as a password, a second factor or a recovery address. A mistake here can lock you out.",
  },
  grant: {
    icon: "grant", name: "Give access", head: (h) => `Give access at ${h}?`, noun: "giving access", one: "access given", many: "accesses given",
    wants: "give access",
    note: "Another program or person could then use the account at this site, also when Airlock is closed. Taking it back is up to you, in the settings of the site.",
  },
  "sign-out": {
    icon: "out", name: "Sign out", head: (h) => `Sign out at ${h}?`, noun: "signing out", one: "sign-out", wants: "sign out",
    note: "The saved login may stop working, on your other devices as well. You would have to sign in again.",
    all: ["Allow every sign-out", "signing out"],
  },
  change: {
    icon: "edit", name: "Change something", head: (h) => `Change something at ${h}?`, noun: "a change", one: "change", wants: "change something",
    all: ["Allow every change", "changes"],
  },
  upload: { icon: "up", name: "Upload files", head: (h, n) => `Upload ${n === 1 ? "a file" : `${n || ""} files`.trim()} to ${h}?`, noun: "an upload", one: "upload", wants: "upload files" },
  handoff: { icon: "help", name: "Needs your help", head: () => "The agent needs your help", noun: "your help", one: "time", wants: "your help" },
};

/** A question whose kind is not known can be anything that changes something. */
export const kindOf = (k: Kind | null) => KINDS[k ?? "change"];

export const headOf = (q: { kind: Kind | null; host: string; files: unknown[] }) =>
  kindOf(q.kind).head(plain(q.host) || "a page without an address", q.files.length);

/** Such as "2 payments and 1 upload". */
export const allowedInWords = (all: [Kind | null, number][]) =>
  all.map(([k, n]) => count(n, kindOf(k).one, kindOf(k).many)).join(", ");
