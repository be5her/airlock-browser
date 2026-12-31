import type { Order, PastSession } from "./api";
import type { HistoryFilters } from "./past";

export type Page = "start" | "questions" | "accounts" | "history" | "settings" | { run: string };
export type Section = "ai" | "outside" | "language" | "passphrase" | "browser" | "history" | "updates";

/** Ways from one page of the main window to another. */
export interface Go {
  to: (page: Page) => void;
  /** Shows a task, `t:` and its id, or a session of an agent from outside, `s:` and its id. */
  run: (key: string) => void;
  /** Shows the record of a session, at one entry of it if that is given. */
  past: (p: PastSession, entry?: number) => void;
  /** Lists the sessions that fit. */
  history: (filters: Partial<HistoryFilters>) => void;
  account: (alias: string) => void;
  addAccount: () => void;
  settings: (section: Section) => void;
  /** Fills in a new task like an earlier one. */
  again: (task: { order: Order }) => void;
  /** Begins a new task in an account. */
  use: (account: string) => void;
}
