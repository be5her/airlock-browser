import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useState } from "react";
import type { Lang } from "./i18n";
import type { Entry } from "./moments";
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
  /** The agent's name for itself, if it is one from outside. */
  agent: string | null;
  /** The task it belongs to, if that was given in the app. */
  task: string | null;
  /** If the agent waits no longer, the seconds for which an answer still counts. */
  left: number | null;
  /** What the agent in the app has written last. */
  writes: string | null;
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
  agent: string | null;
  task: string | null;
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
  /** What stands out on its way, and at which step. */
  course: [mark: "asked" | "stopped" | "steered", step: number][];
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
  /** Milliseconds since 1970. */
  started: number;
  account: string | null;
  /** On a copy of the account that cannot change anything. */
  copy: boolean;
  goal: string;
  /** The user has told the agent to wait. */
  paused: boolean;
  agent: string | null;
  task: string | null;
  guard: Guard | null;
  tabs: { id: number; url: string; active: boolean }[];
  user: boolean;
  busy: boolean;
  idleSeconds: number;
  dialog: [kind: string, message: string, suggestion: string] | null;
  wantsFile: boolean;
}

/** `betaBuilds` and `language` have their own commands. */
export interface Settings {
  chrome: string | null;
  privateHosts: string[];
  blockTrackers: boolean;
  /** 0 keeps no history. */
  historyDays: number;
  /** `null` for that of the system. */
  language: Lang | null;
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
  /** Programs that are connected from outside. */
  clients: { name: string; idle: number }[];
  signingIn: string | null;
  settings: Settings;
  stale: boolean;
  problems: string[];
  cli: string;
  cliFound: boolean;
  update: Update;
}

/** One model of one provider. */
export interface Choice {
  provider: string;
  model: string;
}

export interface Order {
  text: string;
  account: string | null;
  copy: boolean;
  guard: Guard;
  model: Choice;
  url: string | null;
  files: string[];
}

export type TroubleKind =
  | "key-refused" | "not-allowed" | "no-credit" | "limit" | "unreachable" | "overloaded" | "model-gone" | "too-long"
  | "declined" | "odd";

export interface Trouble {
  kind: TroubleKind;
  status: number | null;
  /** In the words of the provider. */
  said: string;
  /** Seconds until it is worth trying again. */
  after: number | null;
}

/** Why a task cannot go on by itself. */
export type Halt =
  | { why: "provider"; provider: string; name: string; trouble: Trouble }
  | { why: "browser"; code: string; message: string }
  | { why: "long" };

export type TaskState =
  | { is: "working" }
  /** It has said something and waits for what the user says to it. */
  | { is: "idle" }
  | { is: "stopped"; halt: Halt }
  | { is: "finished" }
  | { is: "ended"; why: string };

/** What lists show of a task. */
export interface Head {
  id: string;
  /** Seconds since 1970. */
  created: number;
  changed: number;
  name: string;
  short: string;
  order: Order;
  /** The name of its model. */
  model: string;
  state: TaskState;
  usage: { input: number; cached: number; written: number; output: number };
  /** Dollars, as far as they are known. */
  cost: number | null;
}

export interface Status extends Head {
  /** Whether anything can still happen without the user. */
  live: boolean;
  paused: boolean;
  phase: "quiet" | "opening" | "thinking" | "acting" | "shortening";
  session: string | null;
  /** What the user has written and the model has not read. */
  waiting: string[];
  retry: { trouble: Trouble; at: number } | null;
}

/** What only the conversation has, and not the record of a session. */
export type Own = { at: number } & (
  | { type: "stopped"; halt: Halt }
  | { type: "model"; name: string }
  | { type: "finished" | "reopened" | "shortened" }
);
export type Line = Entry | Own;

export interface View extends Status {
  lines: Line[];
  total: number;
  /** What the model is writing. */
  draft: string;
}

export interface Work {
  tasks: Status[];
  /** Providers that do not work at the moment, by id. */
  troubles: { [provider: string]: Trouble };
}

export interface Attached {
  path: string;
  name: string;
  size: number;
}

export type Wire = "anthropic" | "responses" | "interactions" | "chat";

export interface Model {
  id: string;
  name: string;
  window: number | null;
  output: number | null;
  sees: boolean | null;
}

export interface Provider {
  id: string;
  name: string;
  wire: Wire;
  url: string;
  /** The company that made the protocol, and not a server that is compatible with it. */
  maker: boolean;
  models: Model[];
  /** The last characters of its key. Empty for a short one, and null without one. */
  keyEnd: string | null;
  spent: { month: string; usd: number; tokens: number } | null;
}

export interface Providers {
  list: Provider[];
  model: Choice | null;
  /** Offered when a provider fails. */
  fallback: Choice | null;
}

/** Where a provider is, as it was typed. Without a key, the one that is stored counts. */
export interface Typed {
  id: string;
  wire: Wire;
  url: string;
  key: string | null;
}

/** Dollars for a million tokens that it reads and writes, if they are known. */
export type Offered = Model & { price: [number, number] | null };

/** What another window or the tray asked the main window to open. */
export type Shown = { is: "session" | "task"; id: string } | { is: "page"; name: string };

export interface Note {
  task: string;
  name: string;
  kind: "finished" | "wrote" | "stopped";
  text: string;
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
  takeShown: () => invoke<Shown | null>("take_shown"),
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
  /** Returns the one that counts now. */
  setLanguage: (language: Lang | null) => invoke<Lang>("set_language", { language }),
  applySettings: () => invoke<void>("apply_settings"),
  checkUpdates: () => invoke<void>("check_updates"),
  downloadUpdate: () => invoke<void>("download_update"),
  installUpdate: () => invoke<void>("install_update"),
  openRelease: () => invoke<void>("open_release"),
  setBetaBuilds: (on: boolean) => invoke<void>("set_beta_builds", { on }),
  pauseSession: (session: string, pause: boolean) => invoke<void>("pause_session", { session, pause }),
  /** In short, and without pictures. */
  entries: (session: string, from: number) => invoke<Entry[]>("session_entries", { session, from }),
  tasks: () => invoke<Work>("tasks"),
  taskView: (id: string, from: number) => invoke<View>("task_view", { id, from }),
  pastTasks: () => invoke<Head[]>("past_tasks"),
  attachFiles: () => invoke<Attached[]>("attach_files"),
  startTask: (order: Order) => invoke<string>("start_task", { order, when: when() }),
  tellTask: (id: string, text: string) => invoke<void>("tell_task", { id, text, when: when() }),
  pauseTask: (id: string, pause: boolean) => invoke<void>("pause_task", { id, pause }),
  goOnTask: (id: string, model: Choice | null) => invoke<void>("go_on_task", { id, model }),
  setTaskModel: (id: string, model: Choice) => invoke<void>("set_task_model", { id, model }),
  endTask: (id: string) => invoke<void>("end_task", { id }),
  putAway: (id: string | null) => invoke<void>("put_away", { id }),
  removeTask: (id: string) => invoke<void>("remove_task", { id }),
  providers: () => invoke<Providers>("providers"),
  /** Rejects with a `Trouble`. */
  testProvider: (typed: Typed) => invoke<Offered[]>("test_provider", { typed }),
  saveProvider: (typed: Typed, name: string, models: Model[]) => invoke<string>("save_provider", { typed, name, models }),
  removeProvider: (id: string) => invoke<void>("remove_provider", { id }),
  chooseModels: (model: Choice | null, fallback: Choice | null) => invoke<void>("choose_models", { model, fallback }),
  openProviderPage: (wire: Wire, page: "keys" | "billing") => invoke<void>("open_provider_page", { wire, page }),
  note: () => invoke<Note | null>("note"),
  closeNote: (open: boolean) => invoke<void>("close_note", { open }),
};

/** The date and time where the user is, for the model to know. */
const when = () =>
  new Date().toLocaleString("en-GB", { dateStyle: "full", timeStyle: "long" }) +
  ` (${Intl.DateTimeFormat().resolvedOptions().timeZone})`;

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
