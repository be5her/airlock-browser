import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { type Answer, api, type Pending, type Picture } from "./api";
import { Icon } from "./icons";
import { headOf, kindOf } from "./kinds";
import { plain, size } from "./text";
import { Band, Btn, Confirm, Glass, Link, type Task, useTask } from "./ui";
import { appSays, rich, t } from "./i18n";

/** Long enough that a click meant for something else does not answer. */
const PAUSE = 700;

export interface Answering {
  /** False for a moment after the question appeared, and once it is answered. */
  ready: boolean;
  armed: boolean;
  answer: (a: Answer) => void;
  /** Runs something that also answers the question. */
  instead: (f: () => Promise<void>) => void;
  task: Task;
}

/** The way to answer a question. It starts over with every other `id`. */
export function useAnswer(id: number | null): Answering {
  const [armed, setArmed] = useState<number | null>(null);
  const [sent, setSent] = useState<number | null>(null);
  const task = useTask();
  const { run } = task;
  useEffect(() => {
    setArmed(null);
    if (id === null) return;
    const t = setTimeout(() => setArmed(id), PAUSE);
    return () => clearTimeout(t);
  }, [id]);
  const instead = useCallback(
    (f: () => Promise<void>) => {
      if (id === null || armed !== id) return;
      setSent(id);
      void run(f).then((ok) => ok || setSent(null));
    },
    [id, armed, run],
  );
  const answer = useCallback((a: Answer) => instead(() => api.answer(id!, a).then(() => {})), [id, instead]);
  return { ready: armed === id && sent !== id, armed: armed === id, answer, instead, task };
}

/** The bar that fills while the buttons do not work yet. */
export const Arm = ({ on }: { on: boolean }) => <div className={on ? "arm" : "arm going"} aria-hidden="true" />;

/** The picture of the page around the place the agent wants to use. */
function Crop({ id, most }: { id: number; most: number }) {
  const [picture, setPicture] = useState<Picture | null>(null);
  const [natural, setNatural] = useState<[number, number] | null>(null);
  const [whole, setWhole] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  useEffect(() => {
    let on = true;
    api.picture(id).then((p) => on && setPicture(p), () => {});
    return () => {
      on = false;
    };
  }, [id]);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const o = new ResizeObserver(() => setWidth(el.clientWidth));
    o.observe(el);
    return () => o.disconnect();
  }, [picture]);
  if (!picture?.data) return null;
  const [w, h] = natural ?? [1, 1];
  const spot = picture.spot;
  const scale = (whole || !spot ? 1 : 1.55) * (width / w);
  const high = whole ? h * scale : Math.min(most, h * scale);
  const place = (at: number, all: number, seen: number) => Math.min(Math.max(at * all - seen / 2, 0), Math.max(all - seen, 0));
  const [x, y] = spot ? [place(spot[0], w * scale, width), place(spot[1], h * scale, high)] : [0, 0];
  return (
    <button
      type="button"
      className="pic"
      aria-expanded={whole}
      aria-label={whole ? t("Show only the part around it") : t("Show the whole picture of the page")}
      title={whole ? t("Show less") : t("Show the whole page")}
      onClick={() => setWhole(!whole)}
    >
      <div ref={box} style={{ height: natural ? high : 0 }}>
        <img
          src={`data:image/jpeg;base64,${picture.data}`}
          alt={t("The page when the agent asked")}
          style={{ width: w * scale, left: -x, top: -y }}
          onLoad={(e) => setNatural([e.currentTarget.naturalWidth || 1, e.currentTarget.naturalHeight || 1])}
        />
        {spot && <i className="spot" style={{ left: spot[0] * w * scale - x, top: spot[1] * h * scale - y }} />}
      </div>
    </button>
  );
}

/** An address in which the host stands out. */
export function Address({ url }: { url: string }) {
  const all = plain(url);
  const m = /^([a-z][a-z0-9+.-]*:\/\/)([^/?#]*)(.*)$/is.exec(all);
  if (!m) return <>{all}</>;
  return <>{m[1]}<b>{m[2]}</b>{m[3]}</>;
}

/** What the page shows about the step. Every word of it is the website's. */
export function PageFacts({ page, action, big }: { page: Pending["page"]; action: string; big?: boolean }) {
  const { label, fields, context } = page;
  if (!label && !context && !fields.length) return null;
  const what = /^(click|press|tap|submit)/i.test(action) ? t("Button") : t("Field");
  return (
    <dl className="f" dir="auto">
      {fields.map(([name, value], i) => (
        <div key={i}>
          <dt>{plain(name) || t("(no name)")}</dt>
          <dd dir="auto">{plain(value) || t("(empty)")}</dd>
        </div>
      ))}
      {label && <div><dt>{what}</dt><dd dir="auto" className={big && label.length < 40 ? "big" : ""}>{plain(label)}</dd></div>}
      {context && <div><dt>{t("Around it")}</dt><dd dir="auto">{plain(context)}</dd></div>}
    </dl>
  );
}

function useNow(every: number) {
  const [now, set] = useState(Date.now);
  useEffect(() => {
    const t = setInterval(() => set(Date.now()), every);
    return () => clearInterval(t);
  }, [every]);
  return now;
}

const brief = (s: number) => (s < 60 ? t("{s} s", { s: Math.max(s, 0) }) : t("{m} min", { m: Math.floor(s / 60) }));

/** How long the agent has waited. */
export function Waited({ q }: { q: Pending }) {
  const now = useNow(1000);
  return <>{brief(Math.floor(now / 1000) - q.asked)}</>;
}

/** The agent went on, but an answer still counts for a while. */
function Late({ q }: { q: Pending }) {
  const now = useNow(1000);
  const from = useRef({ left: q.left, at: Date.now() });
  if (from.current.left !== q.left) from.current = { left: q.left, at: Date.now() };
  if (q.waiting) return null;
  const left = q.left === null ? null : Math.max(0, Math.round(q.left - (now - from.current.at) / 1000));
  return (
    <Band kind="warn" icon="hist">
      {left === null
        ? rich("<b>The agent stopped waiting.</b> Your answer still counts if it tries again soon.")
        : rich("<b>The agent stopped waiting.</b> Your answer still counts if it tries again within <b>{time}</b>.", { time: `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}` })}
    </Band>
  );
}

/** Everything there is to know before an answer. */
export function QuestionBody({ q, form, open }: {
  q: Pending;
  /** Beside the live page, in its own window, or in the list of questions. */
  form: "side" | "window" | "list";
  open?: () => void;
}) {
  const kind = kindOf(q.kind);
  const host = plain(q.host) || t("a page without an address");
  const inside = q.inside && plain(q.inside);
  const { label, fields, context } = q.page;
  const says = q.message ?? (form === "side" ? null : q.writes);
  const side = form === "side";
  const list = form === "list";
  const did = appSays(plain(q.action));
  const short = plain(label).slice(0, 80) + (plain(label).length > 80 ? "…" : "");
  const step = <>{did.charAt(0).toUpperCase() + did.slice(1)}{short && <> “<bdi>{short}</bdi>”</>}</>;
  const own = (
    <dl className="kv">
      {q.kind !== "handoff" && <><dt>{t("Step")}</dt><dd><b>{step}</b></dd></>}
      <dt>{t("Address")}</dt><dd className="mono" dir="ltr"><Address url={q.url} /></dd>
      {inside && <><dt>{t("Inside")}</dt><dd>{t("{site}, as a frame", { site: inside })}</dd></>}
      {list && <><dt>{t("Account")}</dt><dd>{q.account ? plain(q.account) : t("None")}</dd></>}
      {list && q.goal && <><dt>{t("Task")}</dt><dd dir="auto">{plain(q.goal)}</dd></>}
      {list && <><dt>{t("Agent")}</dt><dd>{q.task ? t("Yours, in Airlock") : t("{agent}, from outside", { agent: plain(q.agent ?? "") || t("Unknown") })}</dd></>}
    </dl>
  );
  const agent = says && (
    <Glass who={t("The agent writes")} icon="agent"><p className="said" dir="auto">{plain(says)}</p></Glass>
  );
  return (
    <>
      <Late q={q} />
      <div className="qh">
        <span className="ic-b ask"><Icon name={kind.icon} /></span>
        <div>
          <div className="s b m2">{t(kind.name)}</div>
          <h2 className="h2">{headOf(q)}</h2>
        </div>
      </div>
      {inside && (
        <div className="row s m2 wrap">
          <span className="nest"><Icon name="globe" />{inside} <span className="nest"><b>{host}</b></span></span>
          {!side && t("a frame inside the site")}
        </div>
      )}
      {form === "window" && (
        <div className="row s m2 meta">
          <span className="row"><Icon name="key" /><b>{q.account ? plain(q.account) : t("No account")}</b></span>
          <span className="row min0">
            <Icon name="agent" />
            <span className="el" dir="auto">{plain(q.goal) || t("A task without a goal")}{!q.task && t(", from {agent}", { agent: plain(q.agent ?? "") || t("an unknown agent") })}</span>
          </span>
        </div>
      )}
      {kind.note && <p className="s m2">{t(kind.note)}</p>}
      {q.files.length > 0 && (
        <div className="leaves">
          <div className="s b">{q.files.length === 1 ? t("This file leaves your computer") : t("These files leave your computer")}</div>
          {q.files.map((f) => (
            <div className="row" key={f.path}>
              <Icon name="file" />
              <span className="grow" dir="ltr" title={plain(f.path)}>
                <b>{plain(f.path).split(/[\\/]/).at(-1)}</b>
                <small className="path">{plain(f.path)}</small>
              </span>
              <span className="nw">{size(f.size)}</span>
            </div>
          ))}
        </div>
      )}
      <div className={list ? "qtwo" : "qone"}>
        {(label || context || fields.length > 0 || !side) && (
          <Glass who={inside ? t("{host} and {inside} show", { host, inside }) : t("{host} shows", { host })} flush>
            {!side && <Crop id={q.id} most={list ? 200 : 124} />}
            <div className="in0"><PageFacts page={q.page} action={q.action} big /></div>
          </Glass>
        )}
        <div className="qone">
          {agent}
          {own}
          {list && open && <div><Link onClick={open}>{t("Open the session")}</Link></div>}
        </div>
      </div>
    </>
  );
}

/** The buttons. None of them has the focus by itself, so no key answers by accident. */
export function Answers({ q, by, wide, open, steering }: {
  q: Pending;
  by: Answering;
  wide?: boolean;
  /** Leads to the page, where the user can take over. */
  open?: () => void;
  steering?: boolean;
}) {
  const [asking, setAsking] = useState(false);
  const off = !by.ready;
  const kind = (k: string) => (off ? "off " : "") + k;
  const failed = by.task.error && <Band kind="no" icon="warn" alert>{appSays(plain(by.task.error))}</Band>;
  if (q.kind === "handoff")
    return (
      <>
        {failed}
        {open && !steering && <Btn kind={kind(off ? "lg" : "pri lg")} icon="hand" disabled={off} onClick={open}>{t("Open the page")}</Btn>}
        <div className="two">
          <Btn kind={kind("")} icon="x" disabled={off} onClick={() => by.answer("deny")}>{t("I won't do this")}</Btn>
          <Btn kind={kind(steering ? "you" : "")} icon="ok" disabled={off} onClick={() => by.answer("allow-once")}>{t("Done, go on")}</Btn>
        </div>
      </>
    );
  const all = q.kind && kindOf(q.kind).all;
  const every = all && (
    <Btn kind={kind(wide ? "qt" : "qt sm")} disabled={off} onClick={() => setAsking(true)}>{t("{what} here…", { what: t(all[0]) })}</Btn>
  );
  return (
    <>
      {failed}
      {steering && <p className="s m2">{t("Allowing this gives the page back to the agent.")}</p>}
      <div className={wide ? "row" : "two"}>
        <Btn kind={kind("lg")} icon="x" disabled={off} onClick={() => by.answer("deny")}>{t("Don't allow")}</Btn>
        <Btn kind={kind(off ? "lg" : "pri lg")} icon="ok" disabled={off} onClick={() => by.answer("allow-once")}>{t("Allow once")}</Btn>
        {wide && every && <><span className="sp" />{every}</>}
      </div>
      {!wide && every}
      {asking && all && (
        <Confirm
          close={() => setAsking(false)}
          ask={{
            title: t("{what} at {host}?", { what: t(all[0]), host: plain(q.host) }),
            about: (
              <>
                <p>
                  {rich("Airlock will not ask again about <b>{what}</b> on this site until this session ends. Everything else still asks.", { what: t(all[1]) })}
                </p>
                <p className="row s m2"><Icon name="hist" />{t("Each one is still written to the history.")}</p>
              </>
            ),
            yes: t(all[0]),
            icon: kindOf(q.kind).icon,
            no: t("Back"),
            onYes: () => by.answer("allow-session"),
          }}
        />
      )}
    </>
  );
}

/** A question with its buttons. Give it something as `key` that changes when it starts over. */
export function Question({ q, form, open, children }: {
  q: Pending;
  form: "window" | "list";
  open: () => void;
  children?: ReactNode;
}) {
  const by = useAnswer(q.id);
  return (
    <article className="q" aria-label={headOf(q)}>
      <div className="qb" tabIndex={0}>
        {children}
        <QuestionBody q={q} form={form} open={open} />
      </div>
      <Arm on={by.armed} />
      <footer className="qf"><Answers q={q} by={by} wide={form === "list"} open={open} /></footer>
    </article>
  );
}
