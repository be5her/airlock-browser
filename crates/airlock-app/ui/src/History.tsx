import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { api, type Digest, type Found, type Head, type History, type Overview, type PastSession } from "./api";
import { Course } from "./Course";
import type { Go } from "./go";
import { Icon } from "./icons";
import { KINDS } from "./kinds";
import { ALL_SESSIONS, allSites, byDay, type HistoryFilters, listed, passes, sitesOf, type What } from "./past";
import { digestCourse } from "./lines";
import { Facts, Replay } from "./Replay";
import { isoDay, lasted, plain, searchWords, since, timeOf } from "./text";
import { arrows, Band, Btn, Link, Marked, Outcome, Pick, Search, Seg, Tag, useAsking, useMedia, useTask } from "./ui";
import type { Past } from "./usePast";
import { appSays, count, listOf, rich, t, type Text } from "./i18n";

export interface HistoryView {
  filters: HistoryFilters;
  /** With the entry, if it is a place that was found. */
  open: { p: PastSession; entry: number | null } | null;
}

/** The conversation that a session belongs to, if it is still there. */
const headOf = (heads: ReadonlyMap<string, Head>, p: PastSession) => (p.task ? heads.get(p.task) : undefined);

const WHATS: [Exclude<What, "">, Text][] = [
  ["asked", "I was asked"],
  ["allowed", "I allowed something"],
  ["refused", "I refused something"],
  ["unanswered", "A question got no answer"],
  ["help", "It asked for my help"],
  ["took-over", "I took over"],
  ["stopped", "Airlock stopped something"],
  ["failed", "A step failed"],
  ["expired", "The login had expired"],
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
          error = t("Some records could not be searched: {why}", { why: appSays(plain(String(e))) });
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
    const timer = setTimeout(() => void run(), 250);
    return () => {
      on = false;
      clearTimeout(timer);
    };
  }, [list, open, again, query]);
  const current = query !== "" && state.query === query;
  const found = current ? state.found : new Map<string, Found | null>();
  return { found, error: current ? state.error : null, left: query ? names.filter((n) => !found.has(n)).length : 0 };
}

interface RowProps {
  p: PastSession;
  head: Head | undefined;
  d: Digest | undefined;
  unread: boolean;
  hit: Found | null | undefined;
  words: string[];
  small: boolean;
  open: (entry?: number) => void;
}

function Row({ p, head, d, unread, hit, words, small, open }: RowProps) {
  const sites = sitesOf(p, d);
  const some = listOf(sites.slice(0, 2).map(plain));
  const shown = sites.length > 2 ? t("{what} and {n} more", { what: some, n: sites.length - 2 }) : some;
  const from = p.task ? "" : (plain(p.agent ?? "") ? t("from {agent}", { agent: plain(p.agent!) }) : t("from outside"));
  const about: ReactNode[] = [
    <Marked key="who" text={!p.account ? t("No account") : p.copy ? t("{account} (read-only copy)", { account: plain(p.account) }) : plain(p.account)} words={words} />,
    shown && <Marked key="sites" text={shown} words={words} />,
    from && <Marked key="from" text={from} words={words} />,
  ].filter(Boolean);
  const until = d && !p.open ? lasted(d.until - p.at * 1000) : "";
  const title = plain(head?.name ?? "") || plain(p.goal);
  const facts = (
    <span className="row wrap facts">
      {p.open && <Tag kind="ok" icon="agent">{t("Open now")}</Tag>}
      {d?.health.state === "altered" && <Tag kind="no" icon="warn">{t("Record was altered")}</Tag>}
      {d?.health.state === "cut-short" && <Tag kind="warn" icon="hist">{t("End may be missing")}</Tag>}
      {unread && <Tag kind="no" icon="warn">{t("Cannot be read")}</Tag>}
      {d ? <Facts d={d} /> : !unread && <span className="s m">…</span>}
    </span>
  );
  return (
    <li>
      <button type="button" className="td" data-row data-name={p.name} title={plain(p.goal)} onClick={() => open()}>
        <b>{timeOf(p.at * 1000)}</b>
        <span className="tx">
          <span className="b el" dir="auto">{title ? <Marked text={title} words={words} /> : t("No goal given")}</span>
          <small className="s m2 el">{about.map((a, i) => <span key={i}>{i > 0 && t(", ")}<bdi>{a}</bdi></span>)}</small>
          {small && facts}
        </span>
        {!small && <span>{d && <Course ticks={digestCourse(d.steps, d.course, p.open)} mini />}</span>}
        {!small && facts}
        {!small && <span className="s m2 when">{d && count(d.steps, "step")}<br />{until}</span>}
      </button>
      {hit && hit.count > 0 && (
        <ul className="hits">
          {hit.hits.map((h) => (
            <li key={h.entry}>
              <button type="button" data-row onClick={() => open(h.entry)}>
                <time>{timeOf(h.at, true)}</time>
                <span className="mono" dir="auto"><Marked text={plain(h.text)} words={words} /></span>
              </button>
            </li>
          ))}
          {hit.count > hit.hits.length && <li className="s m2">{count(hit.count - hit.hits.length, "more place", "more places")}</li>}
        </ul>
      )}
    </li>
  );
}

/** Whether something is wrong with the records, or how far they are checked. */
function Trust({ past, show }: { past: Past; show: () => void }) {
  const all = past.history?.sessions ?? [];
  const bad = all.filter((p) => past.digests.get(p.name)?.health.state === "altered" || past.unread.has(p.name)).length;
  if (!bad) return null;
  return (
    <Band kind="no" icon="warn" alert actions={<Btn kind="sm" onClick={show}>{t("Show what is affected")}</Btn>}>
      {bad === 1
        ? rich("<b>1 record was changed or damaged after it was written.</b> Do not rely on it.")
        : rich("<b>{n} records were changed or damaged after they were written.</b> Do not rely on them.", { n: bad })}
    </Band>
  );
}

function checked(past: Past) {
  const all = past.history?.sessions ?? [];
  const left = all.filter((p) => !past.digests.has(p.name) && !past.unread.has(p.name)).length;
  if (left) return t("Checking the records for changes: {n} of {all}", { n: all.length - left, all: all.length });
  const fine = all.every((p) => !past.unread.has(p.name) && past.digests.get(p.name)?.health.state !== "altered");
  return fine && !past.history?.trouble ? t("No record was changed since it was written.") : "";
}

interface Props {
  o: Overview;
  past: Past;
  /** Conversations, by their id. */
  heads: ReadonlyMap<string, Head>;
  view: HistoryView;
  setView: (v: HistoryView) => void;
  go: Go;
}

/** The sessions that fit what the user looks for. */
function useResult(past: Past, f: HistoryFilters, heads: ReadonlyMap<string, Head>) {
  const now = Date.now();
  const query = f.query.trim();
  const { digests } = past;
  const fits = (past.history?.sessions ?? []).map((p) => [p, passes(p, digests.get(p.name), f, now)] as const);
  const candidates = fits.filter(([, ok]) => ok).map(([p]) => p);
  const unsure = fits.filter(([p, ok]) => ok === null && !past.unread.has(p.name)).length;
  const search = useSearch(candidates, query, past.history);
  const seen = query ? candidates.filter((p) => search.found.get(p.name) || listed(p, digests.get(p.name), query, headOf(heads, p)?.name)) : candidates;
  return { now, query, seen, search, waits: search.left + unsure };
}

function List({ o, past, heads, view, setView, go, last, result }: Props & {
  last: { current: string | null };
  result: ReturnType<typeof useResult>;
}) {
  const { history, digests, unread, want, reload, judge } = past;
  const [most, setMost] = useState(PAGE);
  const task = useTask();
  const [asking, ask] = useAsking();
  const small = useMedia("(max-width: 959px)");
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
  const filtered = query !== "" || Boolean(f.account || f.site || f.when || f.what || f.kind || f.from);
  const accounts = [...new Set([...o.accounts.map((a) => a.alias), ...all.flatMap((p) => p.account ?? [])])].sort((a, b) => a.localeCompare(b));
  const known = useMemo(() => all.flatMap((p) => digests.get(p.name) ?? []), [all, digests]);
  const sites = useMemo(() => allSites(known), [known]);
  const kinds = new Set(known.flatMap((d) => d.kinds));
  const byDate = /^\d/.test(f.when);
  const days = o.settings.historyDays;

  const check = async () => {
    const bad = await api.checkHistory();
    judge(bad);
    // Checking may have noticed something about the list as well.
    await reload();
    const altered = bad.filter(([, h]) => h.state === "altered").length;
    if (altered) throw altered === 1 ? t("1 record was changed after it was written.") : t("{n} records were changed after they were written.", { n: altered });
    return t("Read all records again at {now}. None was changed.", { now: timeOf(Date.now()) });
  };
  const closed = all.filter((p) => !p.open).length;
  const remove = () => ask({
    title: t("Delete the history?"),
    about: (
      <>
        <p>{closed === 1
          ? t("The record of the closed session is deleted for good, and so are the conversations that have ended.")
          : t("The records of all {n} closed sessions are deleted for good, not only those shown here, and so are the conversations that have ended.", { n: closed })}</p>
        <p className="m2">{t("Accounts stay as they are.")}</p>
      </>
    ),
    yes: t("Delete all of it"), no: t("Keep it"), icon: "del",
    onYes: () => void task.run(async () => {
      await api.clearHistory();
      await reload();
      return t("Deleted.");
    }),
  });
  const wrong = (
    <>
      {history?.trouble && (
        <Band kind="no" icon="warn" alert>
          {history.trouble.at !== null
            ? rich("<b>The list of sessions was changed from outside, noticed {when}:</b> {what}.", { when: since(history.trouble.at), what: appSays(history.trouble.what) })
            : rich("<b>The list of sessions was changed from outside:</b> {what}.", { what: appSays(history.trouble.what) })}{" "}
          {t("Sessions may be missing from it. This notice stays until you delete the history.")}
        </Band>
      )}
      {past.error && <Band kind="no" icon="warn" alert actions={<Btn kind="sm" onClick={() => void reload()}>{t("Try again")}</Btn>}>{appSays(plain(past.error))}</Band>}
      <Trust past={past} show={() => setView({ ...view, filters: { ...ALL_SESSIONS, what: "damaged" } })} />
      {search.error && <Band kind="no" icon="warn" alert>{search.error}</Band>}
      <Outcome of={task} />
    </>
  );

  if (history && all.length === 0)
    return (
      <div className="page center">
        {wrong}
        <Course ticks={[14, 30, 46, 62, 78].map((at) => ({ is: "step", at }))} />
        <h1 className="h2">{days > 0 ? t("Nothing has happened yet") : t("The history is turned off")}</h1>
        <p className="m2">
          {days > 0
            ? t("Every session leaves a record here: each step, each question with your answer, and what the agent was shown. It is encrypted, and deleted after {days}.", { days: count(days, "day") })
            : t("Nothing new is recorded. You can turn it on in the settings.")}
        </p>
        {days > 0 ? <Btn kind="pri" icon="play" onClick={() => go.to("start")}>{t("Start a task")}</Btn> : <Btn icon="set" onClick={() => go.settings("history")}>{t("Open the settings")}</Btn>}
      </div>
    );
  return (
    <div className="col fill">
      <div className="top">
        <h1 className="h1">{t("History")}</h1>
        <span className="sp" />
        <Search label={t("Search goals, sites, steps and what pages said")} value={f.query} set={(query) => set({ query })} />
      </div>
      <div className="tools" role="search">
        <Pick label={t("Day")} value={byDate ? "date" : f.when} on={f.when !== ""} set={(v) => set({ when: v === "date" ? isoDay(now) : v })}>
          <option value="">{t("Any day")}</option>
          <option value="today">{t("Today")}</option>
          <option value="yesterday">{t("Yesterday")}</option>
          <option value="week">{t("Last 7 days")}</option>
          <option value="date">{t("On a day…")}</option>
        </Pick>
        {byDate && <span className="in date"><input type="date" aria-label={t("On which day")} value={f.when} max={isoDay(now)} onChange={(e) => e.target.value && set({ when: e.target.value })} /></span>}
        <Pick label={t("Account")} value={f.account} on={f.account !== ""} set={(account) => set({ account })}>
          <option value="">{t("Any account")}</option>
          {accounts.map((a) => <option key={a} value={`is:${a}`}>{plain(a)}</option>)}
          <option value="none">{t("No account")}</option>
        </Pick>
        <Pick label={t("Site")} value={f.site} on={f.site !== ""} set={(site) => set({ site })}>
          <option value="">{t("Any site")}</option>
          {[...new Set([...(f.site ? [f.site] : []), ...sites])].map((s) => <option key={s} value={s}>{plain(s)}</option>)}
        </Pick>
        <Pick label={t("What happened")} value={f.what} on={f.what !== ""} set={(v) => set({ what: v as What })}>
          <option value="">{t("Whatever happened")}</option>
          {WHATS.map(([w, text]) => <option key={w} value={w}>{t(text)}</option>)}
        </Pick>
        {(kinds.size > 0 || f.kind) && (
          <Pick label={t("What it wanted")} value={f.kind} on={f.kind !== ""} set={(v) => set({ kind: v as HistoryFilters["kind"] })}>
            <option value="">{t("Whatever it wanted")}</option>
            {(Object.keys(KINDS) as (keyof typeof KINDS)[]).filter((k) => (kinds.has(k) || k === f.kind) && k !== "handoff").map((k) => (
              <option key={k} value={k}>{t(KINDS[k].wants)}</option>
            ))}
          </Pick>
        )}
        <span className="sp" />
        <Seg
          label={t("Who gave the task")}
          value={f.from}
          set={(from) => set({ from })}
          of={[{ value: "", name: t("All") }, { value: "here", name: t("Started here") }, { value: "outside", name: t("From outside") }]}
        />
      </div>
      {!small && seen.length > 0 && (
        <div className="th history"><span>{t("Time")}</span><span>{t("Task, account and sites")}</span><span>{t("Course")}</span><span>{t("What stands out")}</span><span className="when">{t("Length")}</span></div>
      )}
      <div className="scroll grow" onKeyDown={arrows} ref={list}>
        <div className="inset col">{wrong}</div>
        {!history && !past.error && <p className="empty">{t("Reading the history…")}</p>}
        {filtered && history && (
          <p className="found m2" role="status">
            {rich("<b>{sessions}</b> of {all}", { sessions: count(seen.length, "session"), all: all.length })}{waits > 0 && t(", still looking through {n}…", { n: waits })} <Link onClick={() => set(ALL_SESSIONS)}>{t("Show all")}</Link>
          </p>
        )}
        {filtered && seen.length === 0 && waits === 0 && history && <p className="empty">{t("No session fits.")}</p>}
        {byDay(seen.slice(0, most), now).map(({ day, sessions }) => (
          <section key={day}>
            <h2 className="dayh">{day} <small>{count(sessions.length, "session")}</small></h2>
            <ul className="table history">
              {sessions.map((p) => (
                <Row
                  key={p.name}
                  p={p}
                  head={headOf(heads, p)}
                  d={digests.get(p.name)}
                  unread={unread.has(p.name)}
                  hit={search.found.get(p.name)}
                  words={words}
                  small={small}
                  open={(entry) => setView({ ...view, open: { p, entry: entry ?? null } })}
                />
              ))}
            </ul>
          </section>
        ))}
        {seen.length > most && <div className="inset"><Btn onClick={() => setMost(most + PAGE)}>{t("Show {n} more", { n: Math.min(PAGE, seen.length - most) })}</Btn></div>}
      </div>
      {history && (
        <footer className="foot row s m2">
          <Icon name="lock" />
          <span>{t("Encrypted on this computer.")} {days > 0 ? t("Kept for {days}.", { days: count(days, "day") }) : t("Nothing new is recorded.")} <span role="status">{checked(past)}</span></span>
          <span className="sp" />
          <Link disabled={task.busy} onClick={() => void task.run(check)}>{task.busy ? t("Working…") : t("Check again")}</Link>
          <Link disabled={task.busy || closed === 0} onClick={remove}>{t("Delete history…")}</Link>
        </footer>
      )}
      {asking}
    </div>
  );
}

export function HistoryPage(p: Props) {
  const { view, setView, past, heads, go } = p;
  /** The session that was open before the list. */
  const last = useRef<string | null>(null);
  // Here, so that what was found is still there after looking at one of them.
  const result = useResult(past, view.filters, heads);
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
      head={headOf(heads, now)}
      back={() => {
        last.current = session.name;
        setView({ ...view, open: null });
      }}
      go={go}
    />
  );
}
