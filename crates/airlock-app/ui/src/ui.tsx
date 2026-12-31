import {
  type ButtonHTMLAttributes, type KeyboardEvent as ReactKeyboardEvent, type ReactNode, type Ref, useCallback, useEffect, useId, useRef,
  useState,
} from "react";
import type { Guard } from "./api";
import { Icon, type IconName } from "./icons";
import { pieces, plain } from "./text";
import { appSays, spoken, t, type Text } from "./i18n";

/** Runs something that can fail, and keeps what came of it for `Outcome`. Calls `after` then. */
export function useTask(after?: () => void) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const run = useCallback(async (f: () => Promise<string | void>) => {
    setBusy(true);
    setError(null);
    setDone(null);
    try {
      setDone((await f()) || null);
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setBusy(false);
      after?.();
    }
  }, [after]);
  return { busy, error, done, run };
}
export type Task = ReturnType<typeof useTask>;

export function Outcome({ of }: { of: { error: string | null; done: string | null } }) {
  if (of.error) return <Band kind="no" icon="warn" alert>{appSays(plain(of.error))}</Band>;
  return of.done ? <Band kind="ok" icon="ok">{of.done}</Band> : null;
}

type BtnProps = Omit<ButtonHTMLAttributes<HTMLButtonElement>, "className"> & {
  /** Classes such as `pri`, `sm` or `dan`. */
  kind?: string;
  icon?: IconName;
  /** For a button that has only an icon. */
  label?: string;
  ref?: Ref<HTMLButtonElement>;
};

export const Btn = ({ kind = "", icon, label, children, ...more }: BtnProps) => (
  <button type="button" className={`btn ${kind}${label ? " ic" : ""}`} aria-label={label} title={label} {...more}>
    {icon && <Icon name={icon} full={icon === "hand" && kind.includes("you")} />}
    {children}
  </button>
);

export const Link = ({ children, danger, ...more }: ButtonHTMLAttributes<HTMLButtonElement> & { danger?: boolean }) => (
  <button type="button" className={danger ? "lnk danger" : "lnk"} {...more}>{children}</button>
);

export const Tag = ({ kind = "", icon, children }: { kind?: string; icon?: IconName; children: ReactNode }) => (
  <span className={`tag ${kind}`}>{icon && <Icon name={icon} />}{children}</span>
);

/** A strip across the page: `ask` needs an answer, `no` is trouble, `warn` is worth knowing. */
export const Band = ({ kind = "", icon, alert, children, actions }: {
  kind?: string;
  icon?: IconName;
  alert?: boolean;
  children: ReactNode;
  actions?: ReactNode;
}) => (
  <div className={`band ${kind}`} role={alert ? "alert" : kind === "ok" ? "status" : undefined}>
    {icon && <Icon name={icon} />}
    <div className="grow">{children}</div>
    {actions}
  </div>
);

/** Round corners and the name of the speaker: all that does not come from Airlock. */
export const Glass = ({ who, icon = "globe", flush, children }: {
  who: ReactNode;
  icon?: IconName;
  /** The content brings its own distance to the edge. */
  flush?: boolean;
  children: ReactNode;
}) => (
  <section className="gl">
    <div className="who"><Icon name={icon} /><span>{who}</span></div>
    {flush ? children : <div className="in0">{children}</div>}
  </section>
);

/** Long enough that the second half of a double click does not confirm. */
const PAUSE = 400;

/** A window inside the window. Escape closes it. */
export function Dialog({ close, children, wide }: { close: () => void; children: ReactNode; wide?: boolean }) {
  const box = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const d = box.current;
    const before = document.activeElement;
    d?.showModal();
    return () => {
      d?.close();
      if (before instanceof HTMLElement) before.focus();
    };
  }, []);
  return (
    <dialog
      ref={box}
      className={wide ? "dlg wide" : "dlg"}
      onCancel={(e) => {
        e.preventDefault();
        close();
      }}
      // Its keys are its own.
      onKeyDown={(e) => e.stopPropagation()}
      onPointerDown={(e) => e.target === box.current && outside(e.nativeEvent, box.current) && close()}
    >
      {children}
    </dialog>
  );
}

function outside(e: PointerEvent, box: HTMLElement) {
  const r = box.getBoundingClientRect();
  return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
}

export interface Asking {
  title: string;
  /** What exactly will happen. */
  about: ReactNode;
  yes: string;
  icon?: IconName;
  no?: string;
  /** Nothing gets lost by it. */
  mild?: boolean;
  onYes: () => void;
}

/** Asks once more. The harmless answer has the focus. */
export function Confirm({ ask, close }: { ask: Asking; close: () => void }) {
  const [ready, setReady] = useState(false);
  useEffect(() => {
    const t = setTimeout(() => setReady(true), PAUSE);
    return () => clearTimeout(t);
  }, []);
  return (
    <Dialog close={close}>
      <h2 className="h2">{ask.title}</h2>
      <div className="about">{ask.about}</div>
      <div className="row end">
        <Btn autoFocus onClick={close}>{ask.no ?? t("Cancel")}</Btn>
        <Btn
          kind={ask.mild ? "pri" : "dan"}
          icon={ask.icon}
          disabled={!ready}
          onClick={() => {
            close();
            ask.onYes();
          }}
        >
          {ask.yes}
        </Btn>
      </div>
    </Dialog>
  );
}

/** A dialog that a button of the page can open. */
export function useAsking(): [ReactNode, (a: Asking) => void] {
  const [ask, set] = useState<Asking | null>(null);
  return [ask && <Confirm ask={ask} close={() => set(null)} />, set];
}

/** Something that opens below or above a button, and closes when the user turns elsewhere. */
export function Popup({ button, children, className = "", up, label }: {
  button: (p: { onClick: () => void; "aria-expanded": boolean; "aria-haspopup": "true"; ref: Ref<HTMLButtonElement> }) => ReactNode;
  children: (close: () => void) => ReactNode;
  className?: string;
  up?: boolean;
  label: string;
}) {
  const [open, setOpen] = useState(false);
  const [above, setAbove] = useState(up ?? false);
  const root = useRef<HTMLDivElement>(null);
  const own = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const close = useCallback(() => {
    // Only if nothing else has taken it.
    if (root.current?.contains(document.activeElement)) own.current?.focus();
    setOpen(false);
  }, []);
  useEffect(() => {
    if (!open) return;
    const box = panel.current?.getBoundingClientRect();
    const at = own.current?.getBoundingClientRect();
    if (box && at) setAbove(up ?? (at.bottom + box.height + 8 > innerHeight && at.top > innerHeight - at.bottom));
    const first = "input:not([type=radio]), [aria-checked=true], [role^=menuitem], button";
    panel.current?.querySelector<HTMLElement>(first)?.focus();
    const away = (e: Event) => root.current?.contains(e.target as Node) || setOpen(false);
    document.addEventListener("pointerdown", away);
    document.addEventListener("focusin", away);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("focusin", away);
    };
  }, [open, up]);
  return (
    <div
      className="popup"
      ref={root}
      onKeyDown={(e) => {
        if (!open) return;
        if (e.key === "Escape") {
          e.stopPropagation();
          close();
        } else arrows(e);
      }}
    >
      {button({ onClick: () => setOpen(!open), "aria-expanded": open, "aria-haspopup": "true", ref: own })}
      {open && (
        <div className={`menu ${above ? "above" : ""} ${className}`} ref={panel} role="group" aria-label={label}>{children(close)}</div>
      )}
    </div>
  );
}

/** One line of a menu. */
export const Item = ({ icon, name, about, end, on, danger, disabled, onClick }: {
  icon?: ReactNode;
  name: ReactNode;
  about?: ReactNode;
  end?: ReactNode;
  on?: boolean;
  danger?: boolean;
  disabled?: boolean;
  onClick: () => void;
}) => (
  <button type="button" data-row className={`mi ${on ? "on" : ""} ${danger ? "danger" : ""}`} aria-current={on} disabled={disabled} onClick={onClick}>
    {icon}
    <span className="grow"><b>{name}</b>{about && <small>{about}</small>}</span>
    {end}
  </button>
);

export interface MenuItem {
  icon: IconName;
  name: string;
  about?: string;
  danger?: boolean;
  disabled?: boolean;
  run: () => void;
}

/** The three dots at the end of a line. */
export const More = ({ items, label = t("More"), up }: { items: MenuItem[]; label?: string; up?: boolean }) => (
  <Popup label={label} className="right" up={up} button={(p) => <Btn kind="sm" icon="more" label={label} {...p} />}>
    {(close) =>
      items.map((i) => (
        <Item
          key={i.name}
          icon={<Icon name={i.icon} />}
          name={i.name}
          about={i.about}
          danger={i.danger}
          disabled={i.disabled}
          onClick={() => {
            close();
            i.run();
          }}
        />
      ))}
  </Popup>
);

/** A native list that looks like a button. */
export function Pick({ label, value, set, children, on, kind = "" }: {
  label: string;
  value: string;
  set: (v: string) => void;
  children: ReactNode;
  /** Something else than usual is chosen. */
  on?: boolean;
  kind?: string;
}) {
  return (
    <span className={`pick ${on ? "on" : ""} ${kind}`}>
      <select aria-label={label} value={value} onChange={(e) => set(e.target.value)}>{children}</select>
      <Icon name="chev" />
    </span>
  );
}

/** A few choices side by side, one of which counts. */
export function Seg<T extends string>({ label, value, set, of }: {
  label: string;
  value: T;
  set: (v: T) => void;
  of: { value: T; name: ReactNode; title?: string; disabled?: boolean }[];
}) {
  return (
    <div className="seg" role="group" aria-label={label}>
      {of.map((o) => (
        <button key={o.value} type="button" title={o.title} aria-pressed={o.value === value} disabled={o.disabled} onClick={() => set(o.value)}>
          {o.name}
        </button>
      ))}
    </div>
  );
}

export const Switch = ({ on, set, label, disabled }: { on: boolean; set: (on: boolean) => void; label: string; disabled?: boolean }) => (
  <button type="button" role="switch" className={on ? "sw on" : "sw"} aria-checked={on} aria-label={label} disabled={disabled} onClick={() => set(!on)}><i /></button>
);

/** A label above, and what is wrong with it or worth knowing below. */
export function Field({ name, optional, about, error, children }: {
  name: ReactNode;
  optional?: boolean;
  about?: ReactNode;
  error?: ReactNode;
  children: ReactNode;
}) {
  return (
    <label className={error ? "fld bad" : "fld"}>
      <span>{name}{optional && <i> {t("optional")}</i>}</span>
      {children}
      {error && <span className="errt" role="alert"><Icon name="warn" />{error}</span>}
      {about && <small>{about}</small>}
    </label>
  );
}

/** A field for a secret, which can be looked at. */
export function Secret({ value, set, label, ...more }: {
  value: string;
  set: (v: string) => void;
  label?: string;
  autoFocus?: boolean;
  required?: boolean;
  placeholder?: string;
}) {
  const [seen, setSeen] = useState(false);
  return (
    <span className="in secret">
      <input dir={value || more.placeholder?.startsWith("sk-") ? "ltr" : undefined} type={seen ? "text" : "password"} aria-label={label} autoComplete="off" spellCheck={false} value={value} onChange={(e) => set(e.target.value)} {...more} />
      <button type="button" aria-label={t("Show it")} aria-pressed={seen} onClick={() => setSeen(!seen)}><Icon name="eye" /></button>
    </span>
  );
}

/** A search field. Ctrl+F and / lead to it, Escape empties it. */
export function Search({ value, set, label }: { value: string; set: (v: string) => void; label: string }) {
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => {
    const keys = (e: KeyboardEvent) => {
      const typing = (e.target as HTMLElement).closest?.("input, textarea, select, dialog");
      const find = (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "f";
      if (!find && (e.key !== "/" || e.ctrlKey || e.metaKey || e.altKey || typing)) return;
      e.preventDefault();
      field.current?.focus();
      field.current?.select();
    };
    window.addEventListener("keydown", keys);
    return () => window.removeEventListener("keydown", keys);
  }, []);
  return (
    <span className="in search">
      <Icon name="find" />
      <input
        ref={field}
        type="search"
        aria-label={label}
        placeholder={label}
        title="Ctrl+F"
        autoComplete="off"
        spellCheck={false}
        value={value}
        onChange={(e) => set(e.target.value)}
        onKeyDown={(e) => {
          if (e.key !== "Escape" || !value) return;
          e.stopPropagation();
          e.preventDefault();
          set("");
        }}
      />
      {value && <button type="button" aria-label={t("Clear the search")} onClick={() => { set(""); field.current?.focus(); }}><Icon name="x" /></button>}
    </span>
  );
}

/** Text with the words marked that were looked for. */
export function Marked({ text, words }: { text: string; words: string[] }) {
  return pieces(text, words).map((t, i) => (i % 2 ? <mark key={i}>{t}</mark> : t));
}

/** Lets the arrow keys go from one row of a list to the next. */
export function arrows(e: ReactKeyboardEvent<HTMLElement>) {
  const by = { ArrowDown: 1, ArrowUp: -1 }[e.key];
  if (!by) return;
  const all = [...e.currentTarget.querySelectorAll<HTMLElement>("[data-row]:not(:disabled)")];
  const at = all.indexOf((e.target as HTMLElement).closest<HTMLElement>("[data-row]")!);
  // From the search field of a menu down to its first line.
  if (at < 0 && !((e.target as HTMLElement).closest(".menu") && by > 0)) return;
  const next = all[at + by];
  if (!next) return;
  e.preventDefault();
  next.focus();
}

/** What agents may do, from only looking to nearly everything. */
const guard = (bars: number, texts: { name: Text; short: Text; brief: Text; about: Text }) => spoken({ bars }, texts);
export const GUARDS: { [g in Guard]: ReturnType<typeof guard> } = {
  "read-only": guard(1, {
    name: "Only look",
    short: "Only look",
    brief: "Never change anything",
    about: "Agents can read. Whatever would change something is stopped, and you are not asked.",
  }),
  "every-change": guard(2, {
    name: "Ask before every change",
    short: "Ask at every change",
    brief: "Also harmless ones",
    about: "You are also asked before anything else is saved or changed. Expect many questions.",
  }),
  sensitive: guard(3, {
    name: "Ask before sensitive steps",
    short: "Ask when sensitive",
    brief: "Pay, delete, send, upload…",
    about: "Agents work freely, but you are asked before they pay, delete, send or publish, upload, sign out, give access or change security.",
  }),
};
export const ALL_GUARDS: Guard[] = ["read-only", "every-change", "sensitive"];

export const Bars = ({ of }: { of: Guard }) => (
  <span className="lat" aria-hidden="true">{[1, 2, 3].map((i) => <i key={i} className={i <= GUARDS[of].bars ? "x" : ""} />)}</span>
);

/** The three levels side by side. */
export function Latitude({ value, set, disabled }: { value: Guard; set: (g: Guard) => void; disabled?: boolean }) {
  const name = useId();
  return (
    <div className="lsw" role="radiogroup" aria-label={t("What agents may do")}>
      {ALL_GUARDS.map((g) => (
        <label key={g} className={g === value ? "on" : ""} title={GUARDS[g].about}>
          <input type="radio" name={name} checked={g === value} disabled={disabled} onChange={() => set(g)} />
          <Bars of={g} />
          <b>{GUARDS[g].name}</b>
          <span>{GUARDS[g].brief}</span>
        </label>
      ))}
    </div>
  );
}

/** Copies a text, and says so for a moment. */
export function Copy({ text, label = t("Copy") }: { text: string; label?: string }) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const t = setTimeout(() => setCopied(false), 2500);
    return () => clearTimeout(t);
  }, [copied]);
  const copy = () => navigator.clipboard.writeText(text).then(() => setCopied(true), () => {});
  return <Btn kind="sm" icon={copied ? "ok" : "copy"} onClick={copy}>{copied ? t("Copied") : label}</Btn>;
}

/** Whether the window is at least so wide or high. */
export function useMedia(query: string): boolean {
  const [fits, set] = useState(() => matchMedia(query).matches);
  useEffect(() => {
    const m = matchMedia(query);
    const on = () => set(m.matches);
    on();
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, [query]);
  return fits;
}
