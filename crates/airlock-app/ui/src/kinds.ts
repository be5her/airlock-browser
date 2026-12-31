import type { Kind } from "./api";
import type { IconName } from "./icons";
import { count, plain } from "./text";
import { listOf, type Noun, t, type Text } from "./i18n";

interface About {
  icon: IconName;
  /** Above the question. */
  name: Text;
  /** What Airlock knows, and nothing the page said. */
  head: (host: string, files: number) => string;
  /** For what the user should know before they agree. */
  note?: Text;
  /** Such as "a payment". */
  noun: Text;
  /** Such as "1 payment" or "2 payments". */
  one: Noun;
  many?: string;
  /** What it wanted to do, for the history. */
  wants: Text;
  /** If the user can agree to all at once: the button, and the word for it. The engine knows no others either. */
  all?: [button: Text, word: Text];
}

export const KINDS: Record<Kind, About> = {
  payment: { icon: "pay", name: "Pay or order", head: (h) => t("Pay at {h}?", { h }), noun: "a payment", one: "payment", wants: "It wanted to pay or order" },
  delete: {
    icon: "del", name: "Delete", head: (h) => t("Delete at {h}?", { h }), noun: "deleting", one: "delete", wants: "It wanted to delete something",
    all: ["Allow every delete", "deleting"],
  },
  send: {
    icon: "send", name: "Send or publish", head: (h) => t("Send at {h}?", { h }), noun: "sending", one: "message or post", many: "messages or posts",
    wants: "It wanted to send or publish something", all: ["Allow every send", "sending and publishing"],
  },
  security: {
    icon: "shield", name: "Change security", head: (h) => t("Change security at {h}?", { h }), noun: "a security change", one: "security change",
    wants: "It wanted to change security or access",
    note: "This can change how the account is protected or who can get in, such as a password, a second factor or a recovery address. A mistake here can lock you out.",
  },
  grant: {
    icon: "grant", name: "Give access", head: (h) => t("Give access at {h}?", { h }), noun: "giving access", one: "access given", many: "accesses given",
    wants: "It wanted to give access",
    note: "Another program or person could then use the account at this site, also when Airlock is closed. Taking it back is up to you, in the settings of the site.",
  },
  "sign-out": {
    icon: "out", name: "Sign out", head: (h) => t("Sign out at {h}?", { h }), noun: "signing out", one: "sign-out", wants: "It wanted to sign out",
    note: "The saved login may stop working, on your other devices as well. You would have to sign in again.",
    all: ["Allow every sign-out", "signing out"],
  },
  change: {
    icon: "edit", name: "Change something", head: (h) => t("Change something at {h}?", { h }), noun: "a change", one: "change", wants: "It wanted to change something",
    all: ["Allow every change", "changes"],
  },
  upload: { icon: "up", name: "Upload files", head: (h, n) => n === 1 ? t("Upload a file to {h}?", { h }) : n ? t("Upload {files} to {h}?", { files: count(n, "file"), h }) : t("Upload files to {h}?", { h }), noun: "an upload", one: "upload", wants: "It wanted to upload files" },
  handoff: { icon: "help", name: "Needs your help", head: () => t("The agent needs your help"), noun: "your help", one: "time", wants: "It wanted your help" },
};

/** A question whose kind is not known can be anything that changes something. */
export const kindOf = (k: Kind | null) => KINDS[k ?? "change"];

export const headOf = (q: { kind: Kind | null; host: string; files: unknown[] }) =>
  kindOf(q.kind).head(plain(q.host) || t("a page without an address"), q.files.length);

/** Such as "2 payments and 1 upload". */
export const allowedInWords = (all: [Kind | null, number][]) =>
  listOf(all.map(([k, n]) => count(n, kindOf(k).one, kindOf(k).many)));
