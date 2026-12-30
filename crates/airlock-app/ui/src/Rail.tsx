import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Page } from "./go";
import { Icon, type IconName, Porthole, Triangle } from "./icons";
import { fit, type Run } from "./runs";
import { count } from "./text";
import { arrows, Btn } from "./ui";

/** Height of one session and of the line below them, wide, narrow and in the smallest window. */
const HIGH = { wide: [66, 44], narrow: [92, 34], small: [68, 27] } as const;
/** Height of "Running" above them. */
const HEAD = 27;

const describe = (r: Run) => `${r.name}, ${r.account ?? "no account"}, ${r.says}`;

function Cell({ r, narrow, on, open }: { r: Run; narrow: boolean; on: boolean; open: () => void }) {
  const state = <i className={r.state}>{r.says}</i>;
  return (
    <button
      type="button"
      data-row
      className={`${narrow ? "phw" : "ses"} ${on ? "on" : ""}`}
      aria-current={on ? "page" : undefined}
      aria-label={narrow ? describe(r) : undefined}
      title={describe(r)}
      onClick={open}
    >
      <Porthole of={r.site} state={r.state} />
      {narrow ? (
        <>
          <span className="nm" dir="auto">{r.short}</span>
          <small>{state}</small>
        </>
      ) : (
        <span className="tx">
          <span className="nm" dir="auto">{r.name}</span>
          <span className="mt"><span>{r.account ?? "No account"},</span> {state}</span>
        </span>
      )}
    </button>
  );
}

/** All sessions, for when the sidebar has no room for them. */
function Everything({ all, open, close, at }: { all: Run[]; open: (r: Run) => void; close: () => void; at: string | null }) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    box.current?.querySelector<HTMLElement>("[data-row]")?.focus();
    const away = (e: Event) => box.current?.parentElement?.contains(e.target as Node) || close();
    document.addEventListener("pointerdown", away);
    document.addEventListener("focusin", away);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("focusin", away);
    };
  }, [close]);
  const n = (state: Run["state"], word: string) => {
    const k = all.filter((r) => r.state === state).length;
    return k ? `${k} ${word}` : "";
  };
  return (
    <div
      className="everything"
      ref={box}
      role="dialog"
      aria-label="All sessions"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          close();
        } else arrows(e);
      }}
    >
      <div className="row head">
        <div className="grow">
          <h2 className="h3">{count(all.length, "session")}</h2>
          <p className="s m2">{[n("ask", "ask you"), n("err", "stopped"), n("work", "working"), n("idle", "idle"), n("end", "over")].filter(Boolean).join(", ")}</p>
        </div>
        <Btn kind="sm qt" icon="x" label="Close" onClick={close} />
      </div>
      <div className="scroll">
        {all.map((r) => <Cell key={r.key} r={r} narrow={false} on={r.key === at} open={() => { close(); open(r); }} />)}
      </div>
    </div>
  );
}

export function Rail({ runs, page, narrow, small, questions, warning, update, go }: {
  runs: Run[];
  page: Page;
  narrow: boolean;
  small: boolean;
  questions: number;
  /** Something is wrong with an AI provider. */
  warning: { stopped: number; lines: string[] } | null;
  update: ReactNode;
  go: (p: Page) => void;
}) {
  const at = typeof page === "object" ? page.run : null;
  const list = useRef<HTMLDivElement>(null);
  const [height, setHeight] = useState(480);
  const [all, setAll] = useState(false);
  useLayoutEffect(() => {
    const el = list.current;
    if (!el) return;
    const read = () => setHeight(el.clientHeight);
    read();
    const o = new ResizeObserver(read);
    o.observe(el);
    return () => o.disconnect();
  }, []);
  // It has done its work once another page is open.
  useEffect(() => setAll(false), [page]);
  const [one, more] = HIGH[small ? "small" : narrow ? "narrow" : "wide"];
  const free = height - (narrow ? 4 : HEAD);
  const [seen, rest] = fit(runs, Math.floor(free / one), Math.floor((free - more) / one), at);
  const n = (state: Run["state"]) => rest.filter((r) => r.state === state).length;
  const asks = n("ask");
  const nav = (to: "start" | "questions" | "accounts" | "history" | "settings", icon: IconName, name: string, extra?: ReactNode, below?: ReactNode) => (
    <button
      type="button"
      className={`nav ${page === to ? "on" : ""} ${below ? "prov" : ""}`}
      aria-current={page === to ? "page" : undefined}
      title={below && warning ? `${name}. ${warning.lines.join(", ")}` : undefined}
      onClick={() => go(to)}
    >
      <Icon name={icon} />
      <span>{name}{!narrow && below}</span>
      {extra}
    </button>
  );
  const others = [n("err") && `${n("err")} stopped`, n("work") && `${n("work")} working`, n("idle") && `${n("idle")} idle`, n("end") && `${n("end")} over`];
  return (
    <nav className={`rail ${narrow ? "nar" : "wide"}`} aria-label="Main">
      {nav("start", "start", "Start")}
      {nav("questions", "ask", "Questions", <span role="status" className="count">{questions > 0 && <b className="ct">{questions}</b>}</span>)}
      <div className="sep" />
      <div className="rl" ref={list} onKeyDown={arrows}>
        {!narrow && <div className="rh">{runs.length ? <>Running<span>{runs.length}</span></> : "No agent is working"}</div>}
        {seen.map((r) => <Cell key={r.key} r={r} narrow={narrow} on={r.key === at} open={() => go({ run: r.key })} />)}
        {rest.length > 0 && (
          <button type="button" data-row className={asks ? "more ask" : "more"} aria-expanded={all} onClick={() => setAll(!all)}>
            {narrow ? (asks ? `+${asks} ${asks === 1 ? "asks" : "ask"} you` : `+${rest.length} more`) : (
              <>
                <b>{asks ? `${asks} more ${asks === 1 ? "asks" : "ask"} you` : `${rest.length} more`}</b>
                <span>{others.filter(Boolean).join(", ")}</span>
              </>
            )}
          </button>
        )}
      </div>
      {all && <Everything all={runs} at={at} close={() => setAll(false)} open={(r) => go({ run: r.key })} />}
      <div className="sep" />
      {update}
      {nav("accounts", "key", "Accounts")}
      {nav("history", "hist", "History")}
      {nav(
        "settings", "set", "Settings",
        warning && <Triangle full={warning.stopped > 0} />,
        warning && warning.lines.map((l, i) => <small key={l} className={i ? "b" : ""}>{l}</small>),
      )}
    </nav>
  );
}
