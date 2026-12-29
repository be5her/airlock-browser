import { StrictMode, useCallback, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { Accounts } from "./Accounts";
import { api, type Session, useEvent, useLive } from "./api";
import { HistoryPage } from "./History";
import { Live } from "./Live";
import { Question } from "./Question";
import { SettingsPage } from "./SettingsPage";
import { hostOf, plain } from "./text";
import { UpdateItem } from "./Updates";
import "./styles.css";

type Page = "accounts" | "history" | "settings" | "questions" | { session: string };

function SessionItem({ s, on, asks, open }: { s: Session; on: boolean; asks: boolean; open: () => void }) {
  const url = s.tabs.find((t) => t.active)?.url ?? "";
  const state = asks ? "asks" : s.user ? "user" : s.busy ? "busy" : "idle";
  const said = { asks: "needs your answer", user: "you are steering", busy: "working", idle: "idle" }[state];
  return (
    <li>
      <button className={on ? "item on" : "item"} onClick={open}>
        <i className={`dot ${state}`} />
        <span>
          {s.account ? plain(s.account) : "No account"}{s.copy && " (copy)"}
          <small>{plain(hostOf(url)) || "no page"} · {said}</small>
        </span>
      </button>
    </li>
  );
}

function Home() {
  const [o, refresh] = useLive(api.overview, 1000);
  const [pending] = useLive(api.pending, 2000);
  const [page, setPage] = useState<Page>("accounts");
  const [wide, setWide] = useState(false);
  const shown = useCallback(() => {
    void api.takeShown().then((session) => session && setPage({ session }));
  }, []);
  useEffect(shown, [shown]);
  useEvent("changed", shown);
  if (!o) return null;

  const questions = pending ?? [];
  const session = typeof page === "object" ? o.sessions.find((s) => s.id === page.session) : undefined;
  const nav = (to: "accounts" | "history" | "settings" | "questions", text: string, n = 0) => (
    <button className={page === to ? "item on" : "item"} onClick={() => setPage(to)}>
      {text}
      {n > 0 && <b className="badge">{n}</b>}
    </button>
  );
  return (
    <div className="home">
      <nav className="side" aria-label="Main">
        <p className="brand">Airlock</p>
        {questions.length > 0 && nav("questions", "Questions", questions.length)}
        {nav("accounts", "Accounts")}
        {nav("history", "History")}
        {nav("settings", "Settings")}
        <h2>Sessions</h2>
        {o.sessions.length === 0 && <p className="fine">None. They appear when an agent opens one.</p>}
        <ul>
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
      <main className={session || wide ? "wide" : ""}>
        {o.problems.map((p) => <p key={p} className="error" role="alert">{p}</p>)}
        {session && (
          <Live key={session.id} s={session} questions={questions.filter((q) => q.session === session.id)} refresh={refresh} />
        )}
        {typeof page === "object" && !session && <p className="empty">This session has ended.</p>}
        {page === "accounts" && <Accounts o={o} refresh={refresh} />}
        {page === "history" && <HistoryPage o={o} refresh={refresh} wide={setWide} />}
        {page === "settings" && <SettingsPage o={o} refresh={refresh} />}
        {page === "questions" && (
          <>
            <h1>Questions</h1>
            {questions.length === 0 && <p className="empty">Nothing to answer.</p>}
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
