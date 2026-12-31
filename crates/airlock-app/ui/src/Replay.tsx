import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { api, type Digest, type Head, type Health, type PastSession, type Record } from "./api";
import { Course } from "./Course";
import type { Go } from "./go";
import { Icon, type IconName } from "./icons";
import { headOf, kindOf } from "./kinds";
import { facts } from "./past";
import { Address, PageFacts } from "./Question";
import { course } from "./lines";
import {
  type Entry, MARK_NAMES, type Mark, type Moment, momentOf, moments, neighbour, said, select, type Show, pageAt, wordsIn,
} from "./moments";
import { dayName, lasted, plain, searchWords, timeOf } from "./text";
import { ThenPage } from "./Then";
import { Band, Btn, Link, Marked, Search, Seg, Tag, useAsking, useMedia, useTask } from "./ui";
import { appSays, count, listOf, rich, spoken, t, type Text } from "./i18n";

/** How a mark looks: its colour and its picture. */
export const MARKS: { [m in Mark]: { tag: string; icon: IconName } } = {
  damaged: { tag: "no", icon: "warn" },
  refused: { tag: "no", icon: "x" },
  stopped: { tag: "no", icon: "shield" },
  "sign-in-failed": { tag: "warn", icon: "key" },
  unanswered: { tag: "warn", icon: "hist" },
  allowed: { tag: "", icon: "ok" },
  helped: { tag: "", icon: "help" },
  "took-over": { tag: "you", icon: "hand" },
  "signed-in": { tag: "", icon: "key" },
  failed: { tag: "out", icon: "warn" },
};

export const Facts = ({ d }: { d: Digest }) =>
  facts(d).map((f) => <Tag key={f.mark} kind={MARKS[f.mark].tag} icon={MARKS[f.mark].icon}>{f.text}</Tag>);

const seal = (tag: string, icon: IconName, texts: { text: Text; about: Text }) => spoken({ tag, icon }, texts);
const SEALS: { [s in Health["state"]]: ReturnType<typeof seal> } = {
  whole: seal("ok", "shield", { text: "Record unchanged", about: "This record is complete and unchanged." }),
  open: seal("ok", "shield", { text: "Unchanged so far", about: "Still being written. Unchanged so far." }),
  "cut-short": seal("warn", "hist", { text: "End may be missing", about: "This record ended without being closed, so its last steps may be missing." }),
  altered: seal("no", "warn", { text: "Record was altered", about: "Somebody changed this record after it was written." }),
};

/** The picture and the colour of a moment in the list. */
function look(m: Moment): { icon: IconName; kind: string } {
  const e = m.entries[0];
  const mark = m.marks[0];
  if (mark === "damaged") return { icon: "warn", kind: "no" };
  if (mark === "refused" || mark === "stopped") return { icon: mark === "stopped" ? "shield" : "bar", kind: "no" };
  if (mark === "allowed" || mark === "unanswered" || mark === "helped") return { icon: "ask", kind: "ask" };
  switch (e?.type) {
    case "took-over": return { icon: "hand", kind: "you" };
    case "gave-back": return { icon: "agent", kind: "" };
    case "paused": return { icon: "pause", kind: "you" };
    case "went-on": return { icon: "play", kind: "" };
    case "told": return { icon: "text", kind: "you" };
    case "said": return { icon: "agent", kind: "" };
    case "look": return { icon: "eye", kind: "" };
    case "closed": return { icon: "stop", kind: "" };
    case "act": return { icon: m.marks.includes("failed") ? "x" : e.steps[0]?.startsWith("navigate") ? "globe" : "ok", kind: "" };
    default: return { icon: "chev", kind: "" };
  }
}

/** What belongs to a moment besides the page. All words in it come from pages and agents. */
function About({ e, found, question }: {
  e: Entry | null;
  found: string[];
  /** Leads to the question, if it was asked at an earlier step. */
  question?: () => void;
}): ReactNode {
  const words = (s: string) => <Marked text={plain(s)} words={found} />;
  switch (e?.type) {
    case undefined:
      return <div className="part no"><b className="row"><Icon name="warn" />{t("Cannot be read")}</b><p className="s">{t("This was changed since it was written, so nobody can tell what it said.")}</p></div>;
    case "act":
      // A single step is the title already.
      return e.steps.length > 1 && (
        <div className="part">
          <b>{t("{steps} at once", { steps: count(e.steps.length, "step") })}</b>
          <ol>{e.steps.map((s, i) => <li key={i} dir="auto"><Marked text={said(s)} words={found} /></li>)}</ol>
        </div>
      );
    case "told":
    case "said":
      return <div className="part"><b className="row"><Icon name={e.type === "told" ? "text" : "agent"} />{e.type === "told" ? t("You wrote") : t("The agent wrote")}</b><p className="said" dir="auto">{words(e.text)}</p></div>;
    case "asked": {
      const { page } = e;
      return (
        <div className="part wide">
          <b className="row"><Icon name={kindOf(e.kind).icon} />{headOf(e)}</b>
          <dl className="kv">
            {e.kind !== "handoff" && <><dt>{t("Step")}</dt><dd dir="auto"><Marked text={appSays(plain(e.action))} words={found} /></dd></>}
            {e.inside && <><dt>{t("Inside")}</dt><dd>{t("{site}, as a frame", { site: plain(e.inside) })}</dd></>}
            {e.message && <><dt>{t("Agent")}</dt><dd dir="auto">“{words(e.message)}”</dd></>}
            {e.files.map((f) => <div key={f} className="pair"><dt>{t("File")}</dt><dd dir="ltr">{words(f)}</dd></div>)}
          </dl>
          {(page.label || page.context || page.fields.length > 0) && (
            <section className="gl"><div className="who"><Icon name="globe" /><span>{t("{host} showed", { host: plain(e.host) })}</span></div><div className="in0"><PageFacts page={page} action={e.action} /></div></section>
          )}
        </div>
      );
    }
    case "answered": {
      const help = e.kind === "handoff";
      const verdict = {
        allowed: help ? t("You did what it asked for") : e.lasting ? t("You allowed this for the whole session") : t("You allowed it once"),
        denied: help ? t("You did not want to do this") : t("You did not allow this"),
        unanswered: t("There was no answer in time"),
        "nobody-there": t("There was no answer in time"),
      }[e.outcome];
      const icon = e.outcome === "allowed" ? "ok" : e.outcome === "denied" ? "bar" : "hist";
      return (
        <div className="part">
          <b className="row"><Icon name={icon} />{verdict}</b>
          <p className="s m2">{t("At {time}.", { time: timeOf(e.at, true) })} {question && <Link onClick={question}>{t("Show the question")}</Link>}</p>
        </div>
      );
    }
    case "passed":
      return <div className="part"><b className="row"><Icon name="up" />{t("Sent")}</b><p className="s mono">{words(e.what)}</p><p className="s m2"><Marked text={appSays(plain(e.why))} words={found} /></p></div>;
    case "blocked":
      return <div className="part no"><b className="row"><Icon name="shield" />{t("Airlock stopped this")}</b><p className="s mono">{words(e.what)}</p><p className="s"><Marked text={appSays(plain(e.why))} words={found} /></p></div>;
    case "signed-in":
      return (
        <div className={e.error ? "part no" : "part"}>
          <b className="row"><Icon name="key" />{e.error ? t("The stored login did not work") : t("Signed in with the stored login")}</b>
          {e.error && <p className="s">{appSays(plain(e.error))}</p>}
        </div>
      );
    default:
      return null;
  }
}

/** One recorded session, moment by moment. */
export function Replay({ p, entry, query, digest, head, back, go }: {
  p: PastSession;
  /** Where to start. */
  entry: number;
  query: string;
  digest: Digest | undefined;
  /** Its conversation, if it was started in the app and is still there. */
  head: Head | undefined;
  back: () => void;
  go: Go;
}) {
  const [record, setRecord] = useState<Record | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [n, setN] = useState(0);
  const [show, setShow] = useState<Show>("");
  const [find, setFind] = useState("");
  const [finding, setFinding] = useState(false);
  const [checked, setChecked] = useState<string | null>(null);
  const small = useMedia("(max-width: 859px), (max-height: 599px)");
  const [tab, setTab] = useState<"steps" | "page">("steps");
  const [asking, ask] = useAsking();
  const list = useRef<HTMLOListElement>(null);
  const saving = useTask();
  const first = useRef(true);
  const load = () =>
    api.pastSession(p.name).then(
      (r) => {
        setRecord(r);
        if (first.current) {
          const all = moments(r.entries);
          const at = momentOf(all, entry);
          setN(at);
          // Some of them may have been found elsewhere in the session.
          const words = all[at] ? wordsIn(all[at], searchWords(query)).join(" ") : "";
          setFind(words);
          setFinding(words !== "");
        }
        first.current = false;
      },
      (e) => setError(String(e)),
    );
  const start = useRef(load);
  useEffect(() => void start.current(), []);

  const all: Moment[] = useMemo(() => (record ? moments(record.entries) : []), [record]);
  const words = useMemo(() => searchWords(find), [find]);
  const seen = useMemo(() => select(all, show, words), [all, show, words]);
  const marked = useMemo(() => select(all, "marked", []), [all]);
  const now = all[n];
  useEffect(() => {
    const item = list.current?.querySelector<HTMLElement>("[aria-current=true]");
    item?.scrollIntoView({ block: "nearest" });
    // The focus follows, and starts here.
    if (document.activeElement === document.body || list.current?.contains(document.activeElement)) item?.focus();
    document.querySelector(".gk mark")?.scrollIntoView({ block: "nearest" });
  }, [n, all, words]);
  // What was picked is always in the list.
  useEffect(() => {
    if (all.length && seen.length && !seen.includes(n)) setN(neighbour(seen, n, 1) ?? seen.at(-1)!);
  }, [all, seen, n]);

  const step = (among: number[], by: 1 | -1) => {
    const to = neighbour(among, n, by);
    if (to !== undefined) setN(to);
  };
  const jump = (to: number) => {
    setShow("");
    setFind("");
    setN(to);
  };
  /** Also to one that the filter leaves out. */
  const jumpMarked = (by: 1 | -1) => {
    const to = neighbour(marked, n, by);
    if (to === undefined) return;
    if (seen.includes(to)) setN(to);
    else jump(to);
  };
  const keys = (e: KeyboardEvent) => {
    const at = e.target as HTMLElement;
    if (document.querySelector("dialog[open]") || at.closest?.(".popup")) return;
    if (e.key === "Escape") return back();
    // Forward is where the text runs to.
    const rtl = document.documentElement.dir === "rtl";
    const by = ({ ArrowDown: 1, ArrowUp: -1, ArrowRight: rtl ? -1 : 1, ArrowLeft: rtl ? 1 : -1 } as const)[e.key as "ArrowDown"];
    if (!by || at.closest?.("pre, input, select, .rail, .seg")) return;
    e.preventDefault();
    if (e.shiftKey) jumpMarked(by);
    else step(seen, by);
  };
  // On the window, since nothing may have the focus. Always the latest `keys`.
  const latest = useRef(keys);
  latest.current = keys;
  useEffect(() => {
    const on = (e: KeyboardEvent) => latest.current(e);
    window.addEventListener("keydown", on);
    return () => window.removeEventListener("keydown", on);
  }, []);
  const questions = new Map<string, number>();
  for (const [i, m] of all.entries()) for (const e of m.entries) if (e?.type === "asked" && i <= n) questions.set(e.id, i);

  const save = () => ask({
    title: t("Save a readable copy?"),
    about: (
      <>
        <p>{rich("The text file is <b>not encrypted</b>. Anyone who gets it can read what was on the pages, your messages and the addresses in this session. Pictures are left out.")}</p>
        <p className="row s m2 top0"><Icon name="shield" /><span>{t("Airlock keeps passwords out of the record, so they are not in the file either.")}</span></p>
      </>
    ),
    yes: t("Save unencrypted"), icon: "down", mild: true,
    onYes: () => void saving.run(async () => {
      const to = await api.exportSession(p.name);
      return to ? t("Saved an unencrypted copy as {to}", { to }) : undefined;
    }),
  });
  const until = record ? Math.max(0, ...record.entries.map((e) => e?.at ?? 0)) : 0;
  const sealed = record && SEALS[record.health.state];
  const ticks = useMemo(() => course(record?.entries ?? [], !p.open), [record, p.open]);
  /** Where the moment is on the line. */
  const place = useMemo(() => {
    if (!now) return null;
    const near = ticks.findLast((t) => t.line !== undefined && t.line < now.first + now.entries.length);
    return near?.at ?? 0;
  }, [ticks, now]);
  const count0 = (s: Show) => select(all, s, words).length;
  const url = now ? pageAt(all, n).url : null;
  const title = plain(head?.name ?? "") || plain(p.goal) || t("No goal given");
  const about = now?.entries.map((e, i) => {
    const from = e?.type === "answered" ? questions.get(e.id) : undefined;
    return <About key={i} e={e} found={words} question={from !== undefined && from !== n ? () => jump(from) : undefined} />;
  });
  const hasAbout = now?.entries.some((e) => !e || !["saw", "look", "took-over", "gave-back", "paused", "went-on", "closed"].includes(e.type) && !(e.type === "act" && e.steps.length < 2));

  return (
    <div className={`session replay ${small ? "small" : ""}`}>
      <header className="shead">
        <Btn kind="sm" icon="back" label={t("Back to the history")} onClick={back} />
        <div className="g">
          <h1 className="h3" dir="auto" title={plain(p.goal)}>{title}</h1>
          <div className="row s m2 meta">
            <span>
              {listOf([
                `${dayName(p.at * 1000)} ${timeOf(p.at * 1000)}`,
                p.open ? t("open now") : until > 0 && lasted(until - p.at * 1000),
                digest && count(digest.steps, "step"),
              ])}
            </span>
            {p.account && <span className="mi0"><Icon name="key" /><Link onClick={() => go.account(p.account!)}>{plain(p.account)}</Link>{p.copy && <span className="nw">{t("(read-only copy)")}</span>}</span>}
            {!p.task && <span className="mi0"><Icon name="plug" />{plain(p.agent ?? "") || t("Outside agent")}</span>}
          </div>
        </div>
        <span className="sp" />
        {sealed && !small && <span title={sealed.about}><Tag kind={sealed.tag} icon={sealed.icon}>{sealed.text}</Tag></span>}
        {!small && record && (
          <Link onClick={() => void load().then(() => setChecked(timeOf(Date.now(), true)))}>{checked ? t("Checked at {checked}", { checked }) : p.open ? t("Show new steps") : t("Check again")}</Link>
        )}
        {small && <Seg label={t("What to show")} value={tab} set={setTab} of={[{ value: "steps", name: t("Steps") }, { value: "page", name: t("Page") }]} />}
        {p.open ? (
          <Btn kind="sm" icon="eye" onClick={() => go.run(p.task ? `t:${p.task}` : `s:${p.session}`)}>{t("Watch live")}</Btn>
        ) : head && record?.health.state !== "altered" && (
          <>
            <Btn kind="sm" icon="send" onClick={() => go.run(`t:${head.id}`)}>{t("Continue")}</Btn>
            {!small && <Btn kind="sm" icon="again" onClick={() => go.again(head)}>{t("Use again")}</Btn>}
          </>
        )}
        <Btn kind="sm" icon="down" label={small ? t("Save a copy…") : undefined} disabled={saving.busy || !record} onClick={save}>{!small && t("Save a copy…")}</Btn>
      </header>
      {record?.health.state === "altered" && (
        <Band kind="no flat" icon="warn" alert>
          {rich("<b>Somebody changed this record after it was written:</b> {why}. Do not rely on what it says from there on.", { why: appSays(record.health.why) })}
        </Band>
      )}
      {record?.health.state === "cut-short" && <Band kind="warn flat" icon="hist">{SEALS["cut-short"].about}</Band>}
      {error && <Band kind="no flat" icon="warn" alert>{appSays(plain(error))}</Band>}
      {saving.error && <Band kind="no flat" icon="warn" alert>{appSays(plain(saving.error))}</Band>}
      {saving.done && <Band kind="ok flat" icon="ok">{saving.done}</Band>}
      {!record && !error && <p className="empty">{t("Reading the record…")}</p>}
      {record && all.length === 0 && <p className="empty">{t("Nothing was recorded in this session.")}</p>}
      {all.length > 0 && (
        <div className="main">
          {(!small || tab === "steps") && (
            <section className="rec" aria-label={t("What happened")}>
              <div className="find">
                <div className="row">
                  <Seg
                    label={t("Show")}
                    value={show}
                    set={setShow}
                    of={[
                      { value: "", name: t("All"), title: t("Everything") },
                      { value: "marked", name: t("Marked {n}", { n: count0("marked") }), title: t("All that stands out") },
                      { value: "questions", name: t("Asked {n}", { n: count0("questions") }), title: t("Questions and answers") },
                      { value: "trouble", name: t("Failed {n}", { n: count0("trouble") }), title: t("What was refused or stopped, or did not work") },
                    ]}
                  />
                  <span className="sp" />
                  <Btn kind={finding ? "sm pri" : "sm"} icon="find" label={t("Find in this session")} aria-pressed={finding} onClick={() => { setFinding(!finding); setFind(""); }} />
                </div>
                {(finding || find) && <Search label={t("Find in this session")} value={find} set={setFind} />}
              </div>
              {seen.length === 0 && (
                <div className="empty"><p>{t("Nothing here fits.")}</p><Btn onClick={() => jump(n)}>{t("Show everything")}</Btn></div>
              )}
              <ol className="moments" ref={list}>
                {seen.map((i) => {
                  const m = all[i]!;
                  const { icon, kind } = look(m);
                  return (
                    <li key={i}>
                      <button type="button" className={i === n ? "mom on" : "mom"} aria-current={i === n} onClick={() => { setN(i); if (small) setTab("page"); }}>
                        <time>{timeOf(m.at, true)}</time>
                        <span className={`k ${kind}`}><Icon name={icon} /></span>
                        <span>
                          <span className="two-lines" dir="auto"><Marked text={m.title} words={words} /></span>
                          {m.marks.filter((k) => !(k === "took-over" && m.entries[0]?.type === "took-over")).map((k) => <small key={k}>{MARK_NAMES[k]}</small>)}
                        </span>
                      </button>
                    </li>
                  );
                })}
              </ol>
            </section>
          )}
          {(!small || tab === "page") && (
            <section className="live" aria-label={t("The page at this moment")}>
              <ThenPage name={p.name} all={all} n={n} words={words} />
              {hasAbout && now && (
                <div className="plate about0" key={n}>
                  {url && now.entries.some((e) => e?.type === "asked") && <p className="s mono addr"><Address url={url} /></p>}
                  <div className="parts">{about}</div>
                </div>
              )}
              <div className="tr0">
                <Btn kind="sm" icon="back" label={t("Previous moment")} disabled={neighbour(seen, n, -1) === undefined} onClick={() => step(seen, -1)} />
                <Btn kind="sm" icon="fwd" label={t("Next moment")} disabled={neighbour(seen, n, 1) === undefined} onClick={() => step(seen, 1)} />
                <Course ticks={ticks} at={place} pick={(t) => (t.line === undefined ? jump(all.length - 1) : jump(momentOf(all, t.line)))} />
                <span className="nw">{t("{n} of {all}", { n: n + 1, all: all.length })}</span>
                {!small && marked.length > 0 && (
                  <span className="nw keys0">
                    <kbd>{t("Shift")}</kbd>
                    <Btn kind="sm qt" icon="back" label={t("Previous one that stands out")} disabled={neighbour(marked, n, -1) === undefined} onClick={() => jumpMarked(-1)} />
                    <Btn kind="sm qt" icon="fwd" label={t("Next one that stands out")} disabled={neighbour(marked, n, 1) === undefined} onClick={() => jumpMarked(1)} />
                    {t("what stands out")}
                  </span>
                )}
              </div>
            </section>
          )}
        </div>
      )}
      {asking}
    </div>
  );
}

