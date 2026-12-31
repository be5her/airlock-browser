import { StrictMode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { Accounts, ACCOUNTS, type AccountsView } from "./Accounts";
import { api, type Head, type Overview, type Pending, type Status, useEvent, useLive } from "./api";
import { First } from "./First";
import { TitleBar } from "./frame";
import type { Go, Page, Section } from "./go";
import { HistoryPage, type HistoryView } from "./History";
import { Icon } from "./icons";
import { Locked } from "./Locked";
import { ALL_SESSIONS } from "./past";
import { Questions } from "./Questions";
import { Rail } from "./Rail";
import { keepSites, providerWarning, type Run, runs as allRuns } from "./runs";
import { Session } from "./Session";
import { Settings } from "./Settings";
import { Start } from "./Start";
import { type Draft, draftOf, EMPTY } from "./draft";
import { plain } from "./text";
import { Band, Btn, Copy, useMedia, useTask } from "./ui";
import { UpdateItem } from "./Updates";
import { usePast } from "./usePast";
import { appSays, count, rich, t, useLang } from "./i18n";
import "./styles.css";

const NONE: never[] = [];

/** All conversations, read again when something about the running ones has changed. */
function useHeads(tasks: Status[], locked: boolean): { heads: Head[]; read: () => void } {
  const [heads, setHeads] = useState<Head[]>([]);
  const read = useCallback(() => void api.pastTasks().then(setHeads, () => {}), []);
  // Not for every word that an agent writes.
  const key = tasks.map((t) => `${t.id} ${t.name} ${t.state.is}`).join();
  useEffect(() => {
    if (locked) setHeads([]);
    else read();
  }, [key, locked, read]);
  return { heads, read };
}

/** The session that is open, also when it is no longer among the running ones. */
function useOpen(page: Page, running: Run[], home: (account: string) => string | undefined): { run: Run | null; gone: boolean } {
  const key = typeof page === "object" ? page.run : null;
  const now = running.find((r) => r.key === key) ?? null;
  const last = useRef<Run | null>(null);
  if (now) last.current = now;
  const [stored, setStored] = useState<{ key: string; status: Status | null } | null>(null);
  const missing = key !== null && !now && key.startsWith("t:") ? key : null;
  useEffect(() => {
    if (!missing) return;
    let on = true;
    // An earlier conversation, which nobody works on.
    api.taskView(missing.slice(2), Number.MAX_SAFE_INTEGER).then(
      (status) => on && setStored({ key: missing, status }),
      () => on && setStored({ key: missing, status: null }),
    );
    return () => {
      on = false;
    };
  }, [missing]);
  if (!key || now) return { run: now, gone: false };
  if (missing) {
    if (stored?.key !== missing) return { run: null, gone: false };
    return stored.status ? { run: allRuns([], [stored.status], [], home)[0]!, gone: false } : { run: null, gone: true };
  }
  const was = last.current;
  if (was?.key !== key) return { run: null, gone: true };
  return { run: { ...was, session: null, state: "end", says: t("ended"), questions: [] }, gone: false };
}

function Silent({ why, retry }: { why: string; retry: () => void }) {
  return (
    <div className="page center" role="alert">
      <span className="ic-b no"><Icon name="warn" /></span>
      <h1 className="h2">{t("Airlock does not answer")}</h1>
      <p className="m2">{t("This window works, but the part that runs the sessions does not reply. While it is silent, agents cannot do anything that needs your answer.")}</p>
      <p className="s mono said">{why}</p>
      <div className="row"><Btn kind="pri" icon="again" onClick={retry}>{t("Try again")}</Btn><Copy text={why} label={t("Copy this")} /></div>
    </div>
  );
}

function Home() {
  const known = useLang();
  const [o, refresh, down] = useLive(api.overview, 1000);
  const [pending] = useLive(api.pending, 2000);
  const [work, readWork] = useLive(api.tasks, 3000);
  useEvent("tasks", readWork);
  if (!known) return null;
  if (!o)
    return (
      <div className="app">
        <TitleBar />
        {down ? <Silent why={down} retry={refresh} /> : <p className="empty">{t("Loading…")}</p>}
      </div>
    );
  const both = () => {
    refresh();
    readWork();
  };
  return <Main o={o} pending={pending ?? NONE} work={work} refresh={both} down={down} />;
}

function Main({ o, pending, work, refresh: again, down }: {
  o: Overview;
  pending: Pending[];
  work: Awaited<ReturnType<typeof api.tasks>> | null;
  refresh: () => void;
  down: string | null;
}) {
  // Always the same one, so that nothing starts over with every second.
  const latest = useRef(again);
  latest.current = again;
  const refresh = useCallback(() => latest.current(), []);
  const past = usePast(o);
  const { locked } = o;
  const tasks = work?.tasks ?? NONE;
  const [providers, readProviders] = useLive(api.providers, 20_000);
  const { heads, read: readHeads } = useHeads(tasks, locked);
  const byId = useMemo(() => new Map(heads.map((h) => [h.id, h])), [heads]);
  const [page, setPage] = useState<Page>("start");
  const [section, setSection] = useState<Section>("ai");
  const [accounts, setAccounts] = useState<AccountsView>(ACCOUNTS);
  const [history, setHistory] = useState<HistoryView>({ filters: ALL_SESSIONS, open: null });
  const [draft, setDraft] = useState<Draft>(EMPTY);
  /** The user has seen what comes first, or wants to go on although it is locked. */
  const [skipped, setSkipped] = useState(false);
  // Here, because signing in goes on while another page is open.
  const task = useTask(refresh);

  const home = (account: string) => o.accounts.find((a) => a.alias === account)?.home;
  const sites = useRef(new Map<string, string>());
  const running = keepSites(allRuns(o.sessions, tasks, pending, home), sites.current);
  const { run, gone } = useOpen(page, running, home);

  const leave = useRef<Run | null>(null);
  const at = typeof page === "object" ? page.run : null;
  useEffect(() => {
    // What is over was read, so it no longer belongs to those that run.
    const was = leave.current;
    if (was && was.key !== at && was.task && !was.task.live && (was.task.state.is === "finished" || was.task.state.is === "ended")) {
      void api.putAway(was.task.id).then(refresh);
    }
    leave.current = null;
  }, [at, refresh]);
  if (run) leave.current = run;

  const settings = useCallback((s: Section) => {
    setSection(s);
    setPage("settings");
  }, []);
  const shown = useCallback(() => {
    void api.takeShown().then((s) => {
      if (!s) return;
      setSkipped(true);
      if (s.is === "page") return setPage(s.name === "questions" ? "questions" : "start");
      setPage({ run: `${s.is === "task" ? "t" : "s"}:${s.id}` });
    });
  }, []);
  useEffect(shown, [shown]);
  useEvent("changed", shown);
  useEffect(() => {
    // What was looked for or written tells something as well.
    if (locked) {
      setHistory({ filters: ALL_SESSIONS, open: null });
      setAccounts(ACCOUNTS);
      setDraft(EMPTY);
      setPage((p) => (typeof p === "object" && p.run.startsWith("t:") ? "start" : p));
    }
    setSkipped(false);
    readProviders();
  }, [locked, readProviders]);

  const go: Go = {
    to: (to) => {
      // A second time leads back to the list.
      if (to === "history" && page === to) setHistory({ ...history, open: null });
      if (to === "accounts" && page === to) setAccounts({ ...accounts, open: null, adding: false });
      setPage(to);
    },
    run: (key) => setPage({ run: key }),
    past: (p, entry) => {
      setHistory({ ...history, open: { p, entry: entry ?? null } });
      setPage("history");
    },
    history: (filters) => {
      setHistory({ filters: { ...ALL_SESSIONS, ...filters }, open: null });
      setPage("history");
    },
    account: (alias) => {
      setAccounts({ ...ACCOUNTS, open: alias });
      setPage("accounts");
    },
    addAccount: () => {
      setAccounts({ ...ACCOUNTS, adding: true });
      setPage("accounts");
    },
    settings,
    again: ({ order }) => {
      const next = draftOf(order);
      // The account may have been removed since.
      const there = order.account === null || o.accounts.some((a) => a.alias === order.account);
      setDraft(there ? next : { ...next, account: null, copy: false });
      setPage("start");
    },
    use: (account) => {
      setDraft({ ...draft, account, copy: false });
      setPage("start");
    },
  };

  const wide = useMedia("(min-width: 960px)");
  const small = useMedia("(max-width: 859px), (max-height: 599px)");
  const replaying = page === "history" && history.open !== null && !locked;
  const narrow = !wide || at !== null || replaying;
  const names = new Map(providers?.list.map((p) => [p.id, plain(p.name)]));
  const nothing = !locked && past.history !== null && past.history.sessions.length === 0 && providers?.list.length === 0 &&
    !o.accounts.length && !o.sessions.length && !o.clients.length && !tasks.length;
  const steering = run?.session?.user ? run : null;
  const look = () => setSkipped(true);
  const secret = <Locked refresh={refresh} />;

  const problems = (
    <>
      {o.problems.map((p) => <Band key={p} kind="no flat" icon="warn" alert>{appSays(plain(p))}</Band>)}
      {down && <Band kind="no flat" icon="warn" alert>{t("Airlock does not answer, so this may be out of date: {why}", { why: appSays(plain(down)) })}</Band>}
    </>
  );
  if (!skipped && (locked || nothing) && at === null && !pending.length)
    return (
      <div className="app">
        <TitleBar />
        {problems}
        {locked ? <Locked refresh={refresh} look={look} /> : <First go={go} skip={look} />}
      </div>
    );

  const record = run && past.history?.sessions.find((p) => (run.task ? p.task === run.task.id : p.session === run.key.slice(2)));
  return (
    <div className={`app ${steering ? "you" : ""} ${small ? "sm" : ""}`}>
      <TitleBar>
        {steering ? <><Icon name="hand" full /><span className="el">{t("You are steering {page}", { page: plain(steering.page) || t("the page") })}</span></>
        : pending.length > 0 && at !== null && !pending.some((q) => run?.questions.includes(q)) && (
          <button type="button" className="flag" onClick={() => go.to("questions")}><Icon name="ask" />{pending.length === 1 ? t("A question waits") : count(pending.length, "question waits", "questions wait")}</button>
        )}
      </TitleBar>
      <div className="main">
        <Rail
          runs={running}
          page={page}
          narrow={narrow}
          small={small}
          questions={pending.length}
          warning={providerWarning(work?.troubles ?? {}, names, tasks)}
          update={<UpdateItem u={o.update} refresh={refresh} sessions={o.sessions.length} narrow={narrow} />}
          go={go.to}
        />
        <main className="view">
          {problems}
          {o.signingIn !== null && page !== "accounts" && (
            <Band
              kind="flat"
              icon="key"
              actions={<><Btn kind="sm pri" onClick={() => void api.finishSignIn(true)}>{t("Save login")}</Btn><Btn kind="sm" onClick={() => void api.finishSignIn(false)}>{t("Cancel")}</Btn></>}
            >
              {rich("<b>Sign in to {name} in the browser window.</b> Come back here when you are signed in.", { name: plain(o.signingIn) })}
            </Band>
          )}
          {run && <Session key={run.key} run={run} providers={providers} record={record ?? undefined} refresh={refresh} go={go} />}
          {at !== null && !run && (gone ? (
            <div className="page center">
              <h1 className="h2">{t("This session is not there any more")}</h1>
              <div className="row"><Btn onClick={() => go.to("start")}>{t("To the start")}</Btn>{!locked && <Btn icon="hist" onClick={() => go.history({})}>{t("Open the history")}</Btn>}</div>
            </div>
          ) : <p className="empty">{t("Opening the conversation…")}</p>)}
          {page === "start" && (locked ? secret : <div className="scroll grow"><Start o={o} runs={running} providers={providers} heads={heads} draft={draft} setDraft={setDraft} go={go} /></div>)}
          {page === "questions" && <Questions all={pending} go={go} open={(q) => go.run(q.task ? `t:${q.task}` : `s:${q.session}`)} />}
          {page === "accounts" && (locked ? secret : <Accounts o={o} past={past} task={task} go={go} view={accounts} setView={setAccounts} />)}
          {page === "history" && (locked ? secret : <HistoryPage o={o} past={past} heads={byId} view={history} setView={setHistory} go={go} />)}
          {page === "settings" && (
            <Settings
              o={o}
              providers={providers}
              work={work}
              past={past}
              section={section}
              refresh={() => {
                refresh();
                readProviders();
                readHeads();
              }}
              go={go}
            />
          )}
        </main>
      </div>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Home />
  </StrictMode>,
);
