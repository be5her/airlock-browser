import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useState } from "react";
import type { Entry } from "./replay";
import type { UserInput } from "./input";

export type Kind =
  | "payment" | "delete" | "send" | "security" | "grant" | "sign-out" | "change" | "upload" | "handoff";
export type Answer = "allow-once" | "allow-session" | "deny";
export type Guard = "sensitive" | "every-change" | "read-only";

/** Everything in `page` was written by the website. */
export interface Pending {
  id: number;
  asked: number;
  waiting: boolean;
  session: string;
  account: string | null;
  goal: string;
  kind: Kind | null;
  action: string;
  host: string;
  /** The site around it, for a frame of another site. */
  inside: string | null;
  url: string;
  message: string | null;
  page: { label: string; fields: [string, string][]; context: string };
  files: { path: string; size: number }[];
}

export interface Picture {
  data: string;
  spot: [number, number] | null;
}

export interface Account {
  alias: string;
  home: string;
  sites: string[];
  created: number;
  saved: number | null;
  guard: Guard;
  /** Host for which a name and password are stored. */
  login: string | null;
}

export interface Login {
  url: string;
  user: string;
  password: string;
  totp: string | null;
}

export interface PastSession {
  name: string;
  at: number;
  open: boolean;
  session: string;
  account: string | null;
  copy: boolean;
  goal: string;
  url: string | null;
}

export interface History {
  sessions: PastSession[];
  trouble: { at: number | null; what: string } | null;
  cleared: [at: number, sessions: number] | null;
}

export type Health = { state: "whole" | "open" | "cut-short" } | { state: "altered"; why: string };

/** What came of a session, in numbers. */
export interface Digest {
  name: string;
  health: Health;
  /** Milliseconds since 1970 of what happened last. */
  until: number;
  steps: number;
  sites: string[];
  kinds: Kind[];
  asked: number;
  allowed: number;
  refused: number;
  unanswered: number;
  help: number;
  stopped: number;
  failed: number;
  tookOver: number;
  /** Whether the account was still signed in, the last time that showed. */
  login: boolean | null;
}

/** Where a search found something in a session. */
export interface Found {
  name: string;
  count: number;
  hits: { entry: number; at: number; text: string }[];
}

export interface Record {
  /** `null` where something was changed and cannot be read any more. */
  entries: (Entry | null)[];
  health: Health;
}

export interface Session {
  id: string;
  account: string | null;
  /** On a copy of the account that cannot change anything. */
  copy: boolean;
  goal: string;
  tabs: { id: number; url: string; active: boolean }[];
  user: boolean;
  busy: boolean;
  idleSeconds: number;
  dialog: [kind: string, message: string, suggestion: string] | null;
  wantsFile: boolean;
}

/** `betaBuilds` has its own command. */
export interface Settings {
  chrome: string | null;
  privateHosts: string[];
  blockTrackers: boolean;
  /** 0 keeps no history. */
  historyDays: number;
}

export interface Update {
  current: string;
  /** Whether this copy looks for updates at all. */
  supported: boolean;
  /** Whether it can also install them. */
  installable: boolean;
  /** Why not. */
  note: string | null;
  betaSupported: boolean;
  beta: boolean;
  status: "idle" | "checking" | "latest" | "available" | "downloading" | "ready" | "installing";
  version: string | null;
  percent: number | null;
  error: string | null;
  /** When it last looked, in Unix seconds. */
  checked: number | null;
}

export interface Overview {
  locked: boolean;
  passphrase: boolean;
  accounts: Account[];
  sessions: Session[];
  signingIn: string | null;
  settings: Settings;
  stale: boolean;
  problems: string[];
  cli: string;
  cliFound: boolean;
  update: Update;
}

export interface Frame {
  data: string;
  width: number;
  height: number;
}

export const api = {
  overview: () => invoke<Overview>("overview"),
  pending: () => invoke<Pending[]>("pending"),
  picture: (id: number) => invoke<Picture | null>("picture", { id }),
  answer: (id: number, answer: Answer) => invoke<boolean>("answer", { id, answer }),
  showSession: (session: string) => invoke<void>("show_session", { session }),
  takeShown: () => invoke<string | null>("take_shown"),
  watch: (session: string, onFrame: (f: Frame) => void) => {
    const frames = new Channel<Frame>();
    frames.onmessage = onFrame;
    const started = invoke<void>("watch_session", { session, frames });
    started.catch((e) => console.error(e));
    /** Stops it, also when it has not quite started. */
    return () => void started.then(() => invoke<void>("unwatch", { channel: frames.id }), () => {});
  },
  takeOver: (session: string) => invoke<void>("take_over", { session }),
  giveBack: (session: string) => invoke<void>("give_back", { session }),
  input: (session: string, input: UserInput) => invoke<void>("send_input", { session, input }),
  chooseFiles: (session: string) => invoke<void>("choose_files", { session }),
  closeSession: (session: string) => invoke<void>("close_session", { session }),
  addAccount: (name: string, url: string, sites: string[]) =>
    invoke<string>("add_account", { name, url, sites }),
  signIn: (name: string) => invoke<string>("sign_in", { name }),
  finishSignIn: (save: boolean) => invoke<void>("finish_sign_in", { save }),
  setSites: (name: string, sites: string[]) => invoke<void>("set_sites", { name, sites }),
  setGuard: (name: string, guard: Guard) => invoke<void>("set_guard", { name, guard }),
  setLogin: (name: string, login: Login) => invoke<void>("set_login", { name, login }),
  forgetLogin: (name: string) => invoke<void>("forget_login", { name }),
  history: () => invoke<History>("history"),
  pastSession: (name: string) => invoke<Record>("past_session", { name }),
  /** Entries come without their pictures. */
  pastPicture: (name: string, entry: number) => invoke<string | null>("past_picture", { name, entry }),
  /** Reads all of these records, so ask for a few at a time. */
  digests: (names: string[]) => invoke<Digest[]>("history_digests", { names }),
  searchHistory: (names: string[], query: string) => invoke<Found[]>("search_history", { names, query }),
  /** Asks the user where to, and returns that, or `null` if they changed their mind. */
  exportSession: (name: string) => invoke<string | null>("export_session", { name }),
  checkHistory: () => invoke<[name: string, health: Health][]>("check_history"),
  clearHistory: () => invoke<void>("clear_history"),
  undo: (name: string) => invoke<boolean>("undo_account", { name }),
  remove: (name: string) => invoke<void>("remove_account", { name }),
  unlock: (passphrase: string) => invoke<void>("unlock", { passphrase }),
  lock: () => invoke<void>("lock"),
  setPassphrase: (current: string | null, next: string | null) =>
    invoke<void>("set_passphrase", { current, new: next }),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  applySettings: () => invoke<void>("apply_settings"),
  checkUpdates: () => invoke<void>("check_updates"),
  downloadUpdate: () => invoke<void>("download_update"),
  installUpdate: () => invoke<void>("install_update"),
  openRelease: () => invoke<void>("open_release"),
  setBetaBuilds: (on: boolean) => invoke<void>("set_beta_builds", { on }),
};

export function useEvent(name: string, run: () => void) {
  useEffect(() => {
    const off = listen(name, run);
    return () => void off.then((f) => f());
  }, [name, run]);
}

/** Something the app knows, read again whenever it says so and every `every` ms. */
export function useLive<T>(read: () => Promise<T>, every: number): [T | null, () => void, string | null] {
  const [value, set] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const refresh = useCallback(() => {
    read().then(
      (v) => {
        set(v);
        setError(null);
      },
      (e) => setError(String(e)),
    );
  }, [read]);
  useEvent("changed", refresh);
  useEffect(() => {
    refresh();
    const t = setInterval(() => document.hidden || refresh(), every);
    return () => clearInterval(t);
  }, [refresh, every]);
  return [value, refresh, error];
}
