import { StrictMode, useCallback, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { Accounts, type AccountsView } from "./Accounts";
import { ALL_ACCOUNTS } from "./known";
import { api, type Session, useEvent, useLive } from "./api";
import type { Go } from "./go";
import { HistoryPage, type HistoryView } from "./History";
import { Live } from "./Live";
import { ALL_SESSIONS } from "./past";
import { Question } from "./Question";
import { SettingsPage } from "./SettingsPage";
import { hostOf, plain } from "./text";
import { arrows, useTask } from "./ui";
import { UpdateItem } from "./Updates";
import { usePast } from "./usePast";
import "./styles.css";

type Page = "accounts" | "history" | "settings" | "questions" | { session: string };

function SessionItem({ s, on, asks, open }: { s: Session; on: boolean; asks: boolean; open: () => void }) {
  const url = s.tabs.find((t) => t.active)?.url ?? "";
  const state = asks ? "asks" : s.user ? "user" : s.busy ? "busy" : "idle";
  const said = { asks: "needs your answer", user: "you are steering", busy: "working", idle: "idle" }[state];
  return (
    <li>
      <button className={on ? "item on" : "item"} aria-current={on ? "page" : undefined} data-row onClick={open}>
        <i className={`dot ${state}`} />
        <span>
          {s.account ? plain(s.account) : "No account"}{s.copy && " (copy)"}
          <small>{said} · {plain(hostOf(url)) || "no page"}</small>
        </span>
      </button>
    </li>
  );
}

function Home() {
  const [o, refresh, down] = useLive(api.overview, 1000);
  const [pending] = useLive(api.pending, 2000);
  const past = usePast(o);
  const [page, setPage] = useState<Page>("accounts");
  const [accounts, setAccounts] = useState<AccountsView>({ filters: ALL_ACCOUNTS, open: null });
  const [history, setHistory] = useState<HistoryView>({ filters: ALL_SESSIONS, open: null });
  // Here, because signing in goes on while another page is open.
  const task = useTask(refresh);
  const shown = useCallback(() => {
    void api.takeShown().then((session) => session && setPage({ session }));
  }, []);
  useEffect(shown, [shown]);
  useEvent("changed", shown);
  const locked = o?.locked ?? false;
  useEffect(() => {
    // What was looked for tells something as well.
    if (!locked) return;
    setHistory({ filters: ALL_SESSIONS, open: null });
    setAccounts({ filters: ALL_ACCOUNTS, open: null });
  }, [locked]);
  if (!o)
    return down ? (
      <div className="empty">
        <p className="error" role="alert">Airlock does not answer: {down}</p>
        <button onClick={refresh}>Try again</button>
      </div>
    ) : (
      <p className="empty">Loading…</p>
    );

  const go: Go = {
    to: setPage,
    session: (session) => setPage({ session }),
    past: (p, entry) => {
      setHistory({ ...history, open: { p, entry: entry ?? null } });
      setPage("history");
    },
    history: (filters) => {
      setHistory({ filters: { ...ALL_SESSIONS, ...filters }, open: null });
      setPage("history");
    },
    account: (alias) => {
      setAccounts({ filters: ALL_ACCOUNTS, open: alias });
      setPage("accounts");
    },
  };
  const questions = pending ?? [];
  const session = typeof page === "object" ? o.sessions.find((s) => s.id === page.session) : undefined;
  // The latest, as ids can repeat.
  const record = typeof page === "object" ? past.history?.sessions.find((p) => p.session === page.session) : undefined;
  const wide = session !== undefined || (page === "history" && history.open !== null && !o.locked);
  const nav = (to: "accounts" | "history" | "settings" | "questions", text: string, n = 0) => (
    <button
      className={page === to ? "item on" : "item"}
      aria-current={page === to ? "page" : undefined}
      onClick={() => {
        // A second time leads back to the list.
        if (to === "history" && page === to) setHistory({ ...history, open: null });
        setPage(to);
      }}
    >
      {text}
      {n > 0 && <b className="badge">{n}</b>}
    </button>
  );
  return (
    <div className="home">
      <nav className="side" aria-label="Main">
        <p className="brand">Airlock</p>
        <div role="status">{questions.length > 0 && nav("questions", "Questions", questions.length)}</div>
        {nav("accounts", "Accounts")}
        {nav("history", "History")}
        {nav("settings", "Settings")}
        <h2>Open sessions</h2>
        {o.sessions.length === 0 && <p className="fine">None. They appear when an agent opens one.</p>}
        <ul onKeyDown={arrows}>
          {o.sessions.map((s) => (
            <SessionItem
              key={s.id}
              s={s}
              on={s === session}
              asks={questions.some((q) => q.session === s.id)}
              open={() => setPage({ session: s.id })}
            />
          ))}
        </ul>
        <UpdateItem u={o.update} refresh={refresh} />
      </nav>
      <main className={wide ? "wide" : ""}>
        {o.problems.map((p) => <p key={p} className="error" role="alert">{p}</p>)}
        {down && <p className="error" role="alert">Airlock does not answer, so this may be out of date: {down}</p>}
        {o.signingIn !== null && (
          <div className="notice">
            <span>Sign in to “{plain(o.signingIn)}” in the browser window. Come back here when you are signed in.</span>
            <button className="primary" onClick={() => void api.finishSignIn(true)}>Save login</button>
            <button onClick={() => void api.finishSignIn(false)}>Cancel</button>
          </div>
        )}
        {session && (
          <Live
            key={session.id}
            s={session}
            questions={questions.filter((q) => q.session === session.id)}
            refresh={refresh}
            go={go}
            record={record}
          />
        )}
        {typeof page === "object" && !session && (
          <div className="empty">
            <p>This session has ended.</p>
            {record && <button className="primary" onClick={() => go.past(record)}>See what happened</button>}
          </div>
        )}
        {page === "accounts" && (
          <Accounts o={o} refresh={refresh} past={past} task={task} go={go} view={accounts} setView={setAccounts} />
        )}
        {page === "history" && <HistoryPage o={o} refresh={refresh} past={past} go={go} view={history} setView={setHistory} />}
        {page === "settings" && <SettingsPage o={o} refresh={refresh} />}
        {page === "questions" && (
          <>
            <h1>Questions</h1>
            {questions.length === 0 && (
              <div className="empty">
                <p>Nothing to answer.</p>
                <button onClick={() => go.history({ what: "asked" })}>Earlier questions</button>
              </div>
            )}
            {questions.map((q) => (
              // A card that moves up starts over, or a click could hit another question.
              <div className="card" key={`${q.id} ${questions[0]?.id}`}>
                <Question q={q} onOpen={() => setPage({ session: q.session })} />
              </div>
            ))}
          </>
        )}
      </main>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Home />
  </StrictMode>,
);
