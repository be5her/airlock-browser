import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { Unlock } from "./Accounts";
import { api, type History, type Digest, type Found, type Health, type Overview, type PastSession, type Record } from "./api";
import type { Go } from "./go";
import { ALL_SESSIONS, allSites, byDay, facts, type HistoryFilters, listed, passes, sitesOf, type What } from "./past";
import { KINDS } from "./Question";
import { type Entry, MARK_NAMES, type Moment, momentOf, moments, nameless, neighbour, select, type Show, wordsIn } from "./replay";
import { count, dayName, isoDay, lasted, plain, searchWords, since, timeOf } from "./text";
import { arrows, Confirm, Marked, Outcome, Search, useTask } from "./ui";
import type { Past } from "./usePast";

const HEALTH = {
  whole: "This record is complete and unchanged.",
  open: "Still being written. Unchanged so far.",
  "cut-short": "This record ended without being closed, so its last steps may be missing.",
  altered: "Somebody changed this record after it was written, so do not rely on it",
};

function Seal({ of }: { of: Health }) {
  const bad = of.state === "altered";
  return (
    <p className={bad ? "error" : `seal ${of.state}`} role={bad ? "alert" : undefined}>
      {HEALTH[of.state]}
      {of.state === "altered" && `: ${of.why}.`}
    </p>
  );
}

const who = (p: PastSession) => (p.account ? plain(p.account) + (p.copy ? " (read-only copy)" : "") : "No account");

function Facts({ d }: { d: Digest | undefined }) {
  if (!d) return null;
  return facts(d).map((f) => (
    <span key={f.mark} className={`fact ${f.mark}`}><i className={`dot ${f.mark}`} />{f.text}</span>
  ));
}

function Shot({ load, spot, alt }: { load: () => Promise<string | null>; spot?: [number, number] | null; alt: string }) {
  const [data, setData] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const first = useRef(load);
  useEffect(() => {
    let gone = false;
    first.current().then((d) => gone || (d ? setData(d) : setFailed(true)), () => gone || setFailed(true));
    return () => {
      gone = true;
    };
  }, []);
  if (failed) return <p className="error">The picture cannot be read.</p>;
  if (!data) return <p className="empty">Loading the picture…</p>;
  return (
    <figure>
      <img src={`data:image/jpeg;base64,${data}`} alt={alt} />
      {spot && <i style={{ left: `${spot[0] * 100}%`, top: `${spot[1] * 100}%` }} />}
    </figure>
  );
}

/** One line of the record. All words in it come from pages and agents. */
function Line({ e, picture, found, question }: {
  e: Entry | null;
  picture: () => Promise<string | null>;
  found: string[];
  /** Leads to the question, if it was asked at an earlier step. */
  question?: () => void;
}) {
  const words = (s: string) => <Marked text={plain(s)} words={found} />;
  switch (e?.type) {
    case undefined:
      return <p className="error">This was changed since it was written, and cannot be read any more.</p>;
    case "act":
      // A single step is the title already.
      return e.steps.length > 1 && <ol className="steps">{e.steps.map((s, i) => <li key={i} dir="auto">{words(nameless(s))}</li>)}</ol>;
    case "look":
      return null;
    case "saw":
      return (
        <section>
          <h2>{e.failed ? "It did not work. The agent was told" : "The agent was shown"}</h2>
          {e.image != null && <Shot load={picture} alt="The page as the agent saw it" />}
          <pre className="shown" dir="auto" tabIndex={0}>{words(e.text)}</pre>
        </section>
      );
    case "asked":
      return (
        <section className="said">
          <h2>You were asked: {e.kind ? KINDS[e.kind] : "go on"}</h2>
          <p>{words(e.action)} on {words(e.host)}{e.inside && ` in a frame of ${plain(e.inside)}`}</p>
          {e.message && <p dir="auto">{words(e.message)}</p>}
          {e.page.label && <p className="label" dir="auto">{words(e.page.label)}</p>}
          <dl>
            {e.page.fields.map(([name, value], i) => (
              <div key={i}>
                <dt dir="auto">{words(name)}</dt>
                <dd dir="auto">{words(value)}</dd>
              </div>
            ))}
          </dl>
          {e.files.map((f) => <p key={f} dir="ltr">{words(f)}</p>)}
          {e.page.context && <p className="context" dir="auto">{words(e.page.context)}</p>}
          {e.picture && <Shot load={picture} spot={e.picture.spot} alt="The page when you were asked" />}
        </section>
      );
    case "answered": {
      const help = e.kind === "handoff";
      const verdict = {
        allowed: help ? "You did what it asked for." : e.lasting ? "You allowed this for the whole session." : "You allowed this once.",
        denied: help ? "You did not want to do this." : "You did not allow this.",
        unanswered: "There was no answer in time.",
        "nobody-there": "There was no answer in time.",
      }[e.outcome];
      return (
        <p className={`verdict ${e.outcome}`}>
          {verdict}{" "}
          {question && <button className="quiet" onClick={question}>Show the question</button>}
        </p>
      );
    }
    case "passed":
      return <p>Sent {words(e.what)} <span className="fine">({e.why})</span></p>;
    case "blocked":
      return <p className="verdict denied">Airlock stopped {words(e.what)} <span className="fine">({e.why})</span></p>;
    case "signed-in":
      return <p>{e.error ? `Signing in with the stored login did not work: ${plain(e.error)}` : "Signed in with the stored login."}</p>;
    default:
      return null;
  }
}

const SHOWS: [Show, string][] = [
  ["", "Everything"],
  ["marked", "Important moments"],
  ["questions", "Questions and answers"],
  ["trouble", "Refusals and failures"],
];

function Replay({ p, entry, query, digest, back, go }: {
  p: PastSession;
  /** Where to start. */
  entry: number;
  query: string;
  digest: Digest | undefined;
  back: () => void;
  go: Go;
}) {
  const [record, setRecord] = useState<Record | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [n, setN] = useState(0);
  const [show, setShow] = useState<Show>("");
  const [find, setFind] = useState("");
  const list = useRef<HTMLOListElement>(null);
  const stage = useRef<HTMLElement>(null);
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
          if (all[at]) setFind(wordsIn(all[at], searchWords(query)).join(" "));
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
    stage.current?.querySelector("mark")?.scrollIntoView({ block: "nearest" });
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
  const keys = (e: KeyboardEvent) => {
    const at = e.target as HTMLElement;
    if (e.key === "Escape") return back();
    const by = ({ ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 } as const)[e.key as "ArrowDown"];
    if (!by || at.closest?.("pre, input, select, .side")) return;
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
  const save = () =>
    void saving.run(async () => {
      const to = await api.exportSession(p.name);
      return to ? `Saved an unencrypted copy as ${to}` : undefined;
    });
  const until = record ? Math.max(0, ...record.entries.map((e) => e?.at ?? 0)) : 0;
  const nth = marked.indexOf(n);
  const none = record && all.length === 0;
  return (
    <div className="live replay">
      <header>
        <button onClick={back}>Back</button>
        <div>
          <h1 dir="auto">{p.goal ? `“${plain(p.goal)}”` : "No goal given"}</h1>
          <p className="fine">
            {p.account ? <button className="link" onClick={() => go.account(p.account!)}>{who(p)}</button> : who(p)}
            {" · "}{dayName(p.at * 1000)}, {timeOf(p.at * 1000)}
            {p.open ? " · open now" : until > 0 && ` to ${timeOf(until)} (${lasted(until - p.at * 1000)})`}
          </p>
        </div>
        {p.open && (
          <>
            <button onClick={() => void load()}>Show new steps</button>
            <button onClick={() => go.session(p.session)}>Watch live</button>
          </>
        )}
        <Confirm
          ask="Save it as a text file?"
          about="The file is not encrypted: anybody who can open it can read what was on the pages. Pictures are left out."
          yes="Choose where"
          no="Cancel"
          disabled={saving.busy || !record}
          onYes={save}
        >
          Save a copy
        </Confirm>
      </header>
      {error && <p className="error" role="alert">{error}</p>}
      <Outcome of={saving} />
      {record && (
        <div className="summary">
          <Facts d={digest} />
          <Seal of={record.health} />
        </div>
      )}
      {!record && !error && <p className="empty">Reading the record…</p>}
      {none && <p className="empty">Nothing was recorded in this session.</p>}
      {all.length > 0 && (
        <div className="stage">
          <section className="timeline" aria-label="What happened">
            <div className="tools">
              <Search label="Find in this session" value={find} set={setFind} />
              <select aria-label="Show" value={show} onChange={(e) => setShow(e.target.value as Show)}>
                {SHOWS.map(([s, text]) => <option key={s} value={s}>{text} ({select(all, s, words).length})</option>)}
              </select>
            </div>
            {seen.length === 0 && (
              <div className="empty">
                <p>Nothing here fits.</p>
                <button onClick={() => jump(n)}>Show everything</button>
              </div>
            )}
            <ol className="moments" ref={list}>
              {seen.map((i) => {
                const m = all[i]!;
                return (
                  <li key={i}>
                    <button className={i === n ? "item on" : "item"} aria-current={i === n} onClick={() => setN(i)}>
                      <time>{timeOf(m.at, true)}</time>
                      <span>
                        <span className="what"><Marked text={plain(m.title)} words={words} /></span>
                        {m.marks.map((k) => (
                          <small key={k} className={`fact ${k}`}><i className={`dot ${k}`} />{MARK_NAMES[k]}</small>
                        ))}
                      </span>
                    </button>
                  </li>
                );
              })}
            </ol>
          </section>
          <div className="pane">
            <div className="steer">
              <span className="fine">Step {n + 1} of {all.length}</span>
              <button disabled={neighbour(seen, n, -1) === undefined} onClick={() => step(seen, -1)} title="Arrow up">Previous</button>
              <button disabled={neighbour(seen, n, 1) === undefined} onClick={() => step(seen, 1)} title="Arrow down">Next</button>
              {marked.length > 0 && (
                <span className="group" role="group" aria-label="Important moments">
                  <button disabled={neighbour(marked, n, -1) === undefined} onClick={() => jumpMarked(-1)} aria-label="Previous important moment" title="Shift + arrow up">‹</button>
                  <span className="fine">{nth < 0 ? count(marked.length, "important moment") : `Important ${nth + 1} of ${marked.length}`}</span>
                  <button disabled={neighbour(marked, n, 1) === undefined} onClick={() => jumpMarked(1)} aria-label="Next important moment" title="Shift + arrow down">›</button>
                </span>
              )}
            </div>
            <article className="moment" key={n} ref={stage}>
              {now && <h1 dir="auto">{plain(now.title)}</h1>}
              {now && now.marks.length > 0 && (
                <p className="marks">
                  {now.marks.map((k) => <span key={k} className={`fact ${k}`}><i className={`dot ${k}`} />{MARK_NAMES[k]}</span>)}
                </p>
              )}
              {now?.entries.map((e, i) => {
                const from = e?.type === "answered" ? questions.get(e.id) : undefined;
                return (
                  <Line
                    key={i}
                    e={e}
                    found={words}
                    picture={() => api.pastPicture(p.name, now.first + i)}
                    question={from !== undefined && from !== n ? () => jump(from) : undefined}
                  />
                );
              })}
            </article>
          </div>
        </div>
      )}
    </div>
  );

  /** Also to one that the filter leaves out. */
  function jumpMarked(by: 1 | -1) {
    const to = neighbour(marked, n, by);
    if (to === undefined) return;
    if (seen.includes(to)) setN(to);
    else jump(to);
  }
}

export interface HistoryView {
  filters: HistoryFilters;
  /** With the entry, if it is a place that was found. */
  open: { p: PastSession; entry: number | null } | null;
}

const WHATS: [Exclude<What, "">, string][] = [
  ["asked", "I was asked"],
  ["allowed", "I allowed something"],
  ["refused", "I refused something"],
  ["unanswered", "A question got no answer"],
  ["help", "It asked for my help"],
  ["took-over", "I took over"],
  ["stopped", "Airlock stopped something"],
  ["failed", "A step failed"],
  ["damaged", "The record is changed or incomplete"],
];

/** Sessions whose records are searched in one go. */
const BATCH = 8;
const PAGE = 100;

/** Searches in everything that `sessions` have, a few at a time. Those that are open go on, so
 *  they are searched again whenever the history was read again. */
function useSearch(sessions: PastSession[], query: string, history: History | null) {
  const names = sessions.map((p) => p.name);
  const [state, set] = useState<{ query: string; found: ReadonlyMap<string, Found | null>; error: string | null }>({
    query: "", found: new Map(), error: null,
  });
  const done = useRef(state);
  done.current = state;
  const list = names.join();
  const open = sessions.filter((p) => p.open).map((p) => p.name).join();
  const again = open && history;
  useEffect(() => {
    if (!query) {
      // Open sessions go on, so the same words can be in more of them the next time.
      set((old) => (old.found.size ? { query: "", found: new Map(), error: null } : old));
      return;
    }
    let on = true;
    const run = async () => {
      const found = new Map(done.current.query === query ? done.current.found : []);
      const goOn = new Set(open.split(","));
      const left = list.split(",").filter((n) => n && (!found.has(n) || goOn.has(n)));
      for (let i = 0; on && i < left.length; i += BATCH) {
        const some = left.slice(i, i + BATCH);
        let error: string | null = null;
        const failed = (e: unknown) => {
          error = `Some records could not be searched: ${e}`;
          return [];
        };
        // One that cannot be read must not hide the others.
        const each = async () => {
          const all: Found[] = [];
          for (const n of some) if (on) all.push(...(await api.searchHistory([n], query).catch(failed)));
          return all;
        };
        const hits = await api.searchHistory(some, query).catch(each);
        if (!on) return;
        for (const n of some) found.set(n, hits.find((h) => h.name === n) ?? null);
        set((old) => ({ query, found: new Map(found), error: error ?? (old.query === query ? old.error : null) }));
      }
    };
    // Not for every letter.
    const t = setTimeout(() => void run(), 250);
    return () => {
      on = false;
      clearTimeout(t);
    };
  }, [list, open, again, query]);
  const current = query !== "" && state.query === query;
  const found = current ? state.found : new Map<string, Found | null>();
  return { found, error: current ? state.error : null, left: query ? names.filter((n) => !found.has(n)).length : 0 };
}

function Row({ p, d, unread, hit, words, open }: {
  p: PastSession;
  d: Digest | undefined;
  unread: boolean;
  hit: Found | null | undefined;
  words: string[];
  open: (entry?: number) => void;
}) {
  const sites = sitesOf(p, d);
  const shown = sites.slice(0, 3).join(", ") + (sites.length > 3 ? ` and ${sites.length - 3} more` : "");
  const wanted = d?.kinds.filter((k) => k !== "handoff") ?? [];
  const about: ReactNode[] = [
    <Marked key="who" text={who(p)} words={words} />,
    shown && <Marked key="sites" text={plain(shown)} words={words} />,
    d && count(d.steps, "step"),
    d && !p.open && lasted(d.until - p.at * 1000),
  ].filter(Boolean);
  return (
    <li>
      <button className="session" data-row data-name={p.name} onClick={() => open()}>
        <time>{timeOf(p.at * 1000)}</time>
        <span className="session-what">
          <strong dir="auto">{p.goal ? <>“<Marked text={plain(p.goal)} words={words} />”</> : "No goal given"}</strong>
          <small>{about.map((a, i) => <span key={i}>{i > 0 && " · "}{a}</span>)}</small>
          {wanted.length > 0 && <small>You were asked whether it may {wanted.map((k) => KINDS[k]).join(", ")}.</small>}
          <span className="facts">
            {p.open && <span className="fact now"><i className="dot busy" />open now</span>}
            {d?.health.state === "altered" && <span className="fact damaged"><i className="dot damaged" />changed since it was written</span>}
            {d?.health.state === "cut-short" && <span className="fact">end may be missing</span>}
            {unread && <span className="fact damaged"><i className="dot damaged" />cannot be read</span>}
            <Facts d={d} />
          </span>
        </span>
      </button>
      {hit && hit.count > 0 && (
        <ul className="hits">
          {hit.hits.map((h) => (
            <li key={h.entry}>
              <button className="quiet" onClick={() => open(h.entry)}>
                <time>{timeOf(h.at, true)}</time>
                <span dir="auto"><Marked text={plain(h.text)} words={words} /></span>
              </button>
            </li>
          ))}
          {hit.count > hit.hits.length && <li className="fine">and {count(hit.count - hit.hits.length, "more place", "more places")}</li>}
        </ul>
      )}
    </li>
  );
}

/** Whether the records can be trusted, in one sentence. */
function Trust({ past, show }: { past: Past; show: () => void }) {
  const all = past.history?.sessions ?? [];
  if (!all.length) return null;
  const health = (p: PastSession) => past.digests.get(p.name)?.health.state;
  const n = (state: Health["state"]) => all.filter((p) => health(p) === state).length;
  const [altered, cut] = [n("altered"), n("cut-short")];
  const left = all.filter((p) => !past.digests.has(p.name) && !past.unread.has(p.name)).length;
  const bad = altered + all.filter((p) => past.unread.has(p.name)).length;
  if (bad > 0)
    return (
      <p className="error" role="alert">
        {count(bad, "record was", "records were")} changed or damaged after {bad === 1 ? "it was" : "they were"} written.{" "}
        {altered > 0 && <button className="link" onClick={show}>Show what is affected</button>}
      </p>
    );
  if (left) return <p className="seal" role="status">Checking the records for changes: {all.length - left} of {all.length}</p>;
  // The list itself is bad news enough.
  if (past.history?.trouble) return null;
  return (
    <p className="seal whole">
      {all.length === 1 ? "The record was" : `None of the ${all.length} records was`} {all.length === 1 ? "not changed" : "changed"} since it was written.
      {cut > 0 && <> {count(cut, "session")} ended without being closed, so the last steps may be missing. <button className="link" onClick={show}>Show</button></>}
    </p>
  );
}

interface Props {
  o: Overview;
  past: Past;
  view: HistoryView;
  setView: (v: HistoryView) => void;
  go: Go;
}

/** The sessions that fit what the user looks for. */
function useResult(past: Past, f: HistoryFilters) {
  const now = Date.now();
  const query = f.query.trim();
  const { digests } = past;
  const fits = (past.history?.sessions ?? []).map((p) => [p, passes(p, digests.get(p.name), f, now)] as const);
  const candidates = fits.filter(([, ok]) => ok).map(([p]) => p);
  const unsure = fits.filter(([p, ok]) => ok === null && !past.unread.has(p.name)).length;
  const search = useSearch(candidates, query, past.history);
  const seen = query ? candidates.filter((p) => search.found.get(p.name) || listed(p, digests.get(p.name), query)) : candidates;
  return { now, query, seen, search, waits: search.left + unsure };
}

function List({ o, past, view, setView, last, result }: Props & {
  last: { current: string | null };
  result: ReturnType<typeof useResult>;
}) {
  const { history, digests, unread, want, reload, judge } = past;
  const [most, setMost] = useState(PAGE);
  const task = useTask();
  const list = useRef<HTMLDivElement>(null);
  const all = useMemo(() => history?.sessions ?? [], [history]);
  useEffect(() => want(all.map((p) => p.name)), [all, want]);
  const running = all.some((p) => p.open);
  useEffect(() => {
    if (!running) return;
    const t = setInterval(() => document.hidden || void reload(), 15_000);
    return () => clearInterval(t);
  }, [running, reload]);
  // Back to where the user was.
  useEffect(() => {
    if (!last.current) return;
    const row = list.current?.querySelector<HTMLElement>(`[data-name="${CSS.escape(last.current)}"]`);
    row?.focus({ preventScroll: true });
    row?.scrollIntoView({ block: "center" });
    last.current = null;
  }, [last]);

  const f = view.filters;
  const set = (some: Partial<HistoryFilters>) => {
    setMost(PAGE);
    setView({ ...view, filters: { ...f, ...some } });
  };
  const { now, query, seen, search, waits } = result;
  const words = searchWords(query);
  const filtered = query !== "" || f.account || f.site || f.when || f.what;
  const accounts = [...new Set([...o.accounts.map((a) => a.alias), ...all.flatMap((p) => p.account ?? [])])].sort((a, b) => a.localeCompare(b));
  const known = useMemo(() => all.flatMap((p) => digests.get(p.name) ?? []), [all, digests]);
  const sites = useMemo(() => allSites(known), [known]);
  const kinds = new Set(known.flatMap((d) => d.kinds));
  const byDate = /^\d/.test(f.when);

  const check = async () => {
    const bad = await api.checkHistory();
    judge(bad);
    // Checking may have noticed something about the list as well.
    await reload();
    const altered = bad.filter(([, h]) => h.state === "altered").length;
    if (altered) throw `${count(altered, "record was", "records were")} changed after ${altered === 1 ? "it was" : "they were"} written.`;
    return `Read all records again at ${timeOf(Date.now())}. None was changed.`;
  };
  const clear = async () => {
    await api.clearHistory();
    await reload();
    return "Deleted.";
  };
  const closed = all.filter((p) => !p.open).length;
  const days = o.settings.historyDays;
  return (
    <>
      <div>
        <h1>History</h1>
        <p className="lead">
          What agents did and saw, step by step, and what you answered.
          {days > 0 ? ` Kept encrypted for ${count(days, "day")}.` : " It is turned off in the settings, so nothing new is recorded."}
        </p>
      </div>
      {history?.trouble && (
        <p className="error" role="alert">
          The list of sessions was changed from outside{history.trouble.at && `, noticed ${since(history.trouble.at)}`}:{" "}
          {history.trouble.what}. Sessions may be missing from it. This notice stays until you delete the history.
        </p>
      )}
      {past.error && <p className="error" role="alert">{past.error} <button className="link" onClick={() => void reload()}>Try again</button></p>}
      <Trust past={past} show={() => setView({ ...view, filters: { ...ALL_SESSIONS, what: "damaged" } })} />
      {!history && !past.error && <p className="empty">Loading…</p>}
      {history && all.length === 0 && (
        <p className="empty">{days > 0 ? "Nothing yet. Sessions of agents appear here as soon as they begin." : "There is nothing here."}</p>
      )}
      {all.length > 0 && (
        <div className="filters" role="search">
          <Search label="Search goals, sites, steps and what pages said" value={f.query} set={(query) => set({ query })} />
          <select aria-label="When" value={byDate ? "date" : f.when} onChange={(e) => set({ when: e.target.value === "date" ? isoDay(now) : e.target.value })}>
            <option value="">Any day</option>
            <option value="today">Today</option>
            <option value="yesterday">Yesterday</option>
            <option value="week">Last 7 days</option>
            <option value="date">On a day…</option>
          </select>
          {byDate && <input type="date" aria-label="Day" value={f.when} max={isoDay(now)} onChange={(e) => e.target.value && set({ when: e.target.value })} />}
          <select aria-label="Account" value={f.account} onChange={(e) => set({ account: e.target.value })}>
            <option value="">Any account</option>
            {accounts.map((a) => <option key={a} value={`is:${a}`}>{plain(a)}</option>)}
            <option value="none">No account</option>
          </select>
          <select aria-label="Site" value={f.site} onChange={(e) => set({ site: e.target.value })}>
            <option value="">Any site</option>
            {[...new Set([...(f.site ? [f.site] : []), ...sites])].map((s) => <option key={s} value={s}>{plain(s)}</option>)}
          </select>
          <select aria-label="What happened" value={f.what} onChange={(e) => set({ what: e.target.value as What })}>
            <option value="">Whatever happened</option>
            {WHATS.map(([w, text]) => <option key={w} value={w}>{text}</option>)}
            {kinds.size > 0 && (
              <optgroup label="It wanted to">
                {(Object.keys(KINDS) as (keyof typeof KINDS)[]).filter((k) => kinds.has(k) && k !== "handoff").map((k) => (
                  <option key={k} value={`kind:${k}`}>{KINDS[k]}</option>
                ))}
              </optgroup>
            )}
          </select>
        </div>
      )}
      {filtered && all.length > 0 && (
        <p className="found" role="status">
          {count(seen.length, "session")} of {all.length}
          {waits > 0 && `, still looking through ${waits}…`}
          <button className="link" onClick={() => set(ALL_SESSIONS)}>Show all</button>
        </p>
      )}
      {search.error && <p className="error" role="alert">{search.error}</p>}
      {filtered && seen.length === 0 && waits === 0 && all.length > 0 && <p className="empty">No session fits.</p>}
      <div className="days" ref={list} onKeyDown={arrows}>
        {byDay(seen.slice(0, most), now).map(({ day, sessions }) => (
          <section key={day}>
            <h2>{day} <small>{count(sessions.length, "session")}</small></h2>
            <ul className="past">
              {sessions.map((p) => (
                <Row
                  key={p.name}
                  p={p}
                  d={digests.get(p.name)}
                  unread={unread.has(p.name)}
                  hit={search.found.get(p.name)}
                  words={words}
                  open={(entry) => setView({ ...view, open: { p, entry: entry ?? null } })}
                />
              ))}
            </ul>
          </section>
        ))}
      </div>
      {seen.length > most && <button className="more" onClick={() => setMost(most + PAGE)}>Show {Math.min(PAGE, seen.length - most)} more</button>}
      <Outcome of={task} />
      {all.length > 0 && (
        <div className="row">
          <button disabled={task.busy} onClick={() => void task.run(check)}>{task.busy ? "Working…" : "Check for changes again"}</button>
          <Confirm
            ask="Delete the history?"
            about={`The records of ${closed === 1 ? "the closed session" : `all ${closed} closed sessions`} are deleted for good, not only those shown above. Accounts stay.`}
            yes="Delete all of it"
            disabled={task.busy || closed === 0}
            onYes={() => void task.run(clear)}
          >
            Delete history
          </Confirm>
          {history?.cleared && <span className="fine">Last deleted {since(history.cleared[0])}.</span>}
        </div>
      )}
    </>
  );
}

function Pages(p: Props) {
  const { view, setView, past, go } = p;
  /** The session that was open before the list. */
  const last = useRef<string | null>(null);
  // Here, so that what was found is still there after looking at one of them.
  const result = useResult(past, view.filters);
  if (!view.open) return <List {...p} last={last} result={result} />;
  const { p: session, entry } = view.open;
  // It may have ended since.
  const now = past.history?.sessions.find((s) => s.name === session.name) ?? session;
  return (
    <Replay
      key={session.name}
      p={now}
      entry={entry ?? 0}
      query={entry !== null ? view.filters.query : ""}
      digest={past.digests.get(session.name)}
      back={() => {
        last.current = session.name;
        setView({ ...view, open: null });
      }}
      go={go}
    />
  );
}

export function HistoryPage(p: Props & { refresh: () => void }) {
  return p.o.locked ? <Unlock refresh={p.refresh} /> : <Pages {...p} />;
}
