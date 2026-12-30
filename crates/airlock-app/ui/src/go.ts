import type { PastSession } from "./api";
import type { HistoryFilters } from "./past";

/** Ways from one page of the main window to another. */
export interface Go {
  to: (page: "accounts" | "history" | "settings" | "questions") => void;
  /** Watches a session that runs now. */
  session: (id: string) => void;
  /** Shows the record of a session, at one entry of it if that is given. */
  past: (p: PastSession, entry?: number) => void;
  /** Lists the sessions that fit. */
  history: (filters: Partial<HistoryFilters>) => void;
  account: (alias: string) => void;
}
