import { type KeyboardEvent, useCallback, useEffect, useRef, useState } from "react";
import { Unlock } from "./Accounts";
import { api, type Health, type History, type Overview, type PastSession, type Record } from "./api";
import { KINDS } from "./Question";
import { clock, type Entry, type Moment, moments } from "./replay";
import { hostOf, plain, since } from "./text";
import { Confirm, Outcome, useTask } from "./ui";

const HEALTH = {
  whole: "Complete and unchanged",
  open: "Still open, unchanged so far",
  "cut-short": "Ended without being closed, so its last steps may be missing",
  altered: "Changed since it was written",
};

function Seal({ of }: { of: Health }) {
  return (
    <p className={of.state === "altered" ? "error" : "fine"} role={of.state === "altered" ? "alert" : undefined}>
      {HEALTH[of.state]}
      {of.state === "altered" && `: ${of.why}`}
    </p>
  );
}

const who = (p: PastSession) => (p.account ? plain(p.account) + (p.copy ? " (read-only copy)" : "") : "No account");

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
function Line({ e, picture }: { e: Entry | null; picture: () => Promise<string | null> }) {
  switch (e?.type) {
    case undefined:
      return <p className="error">This was changed since it was written, and cannot be read any more.</p>;
    case "act":
      // A single step is the title already.
      return e.steps.length > 1 && <ol className="steps">{e.steps.map((s, i) => <li key={i} dir="auto">{plain(s)}</li>)}</ol>;
    case "look":
      return null;
    case "saw":
      return (
        <section>
          <h2>{e.failed ? "It did not work. The agent was told" : "The agent was shown"}</h2>
          {e.image != null && <Shot load={picture} alt="The page as the agent saw it" />}
          <pre className="shown" dir="auto" tabIndex={0}>{plain(e.text)}</pre>
        </section>
      );
    case "asked":
      return (
        <section className="said">
          <h2>You were asked: {e.kind ? KINDS[e.kind] : "go on"}</h2>
          <p>{plain(e.action)} on {plain(e.host)}{e.inside && ` in a frame of ${plain(e.inside)}`}</p>
          {e.message && <p dir="auto">{plain(e.message)}</p>}
          {e.page.label && <p className="label" dir="auto">{plain(e.page.label)}</p>}
          <dl>
            {e.page.fields.map(([name, value], i) => (
              <div key={i}>
                <dt dir="auto">{plain(name)}</dt>
                <dd dir="auto">{plain(value)}</dd>
              </div>
            ))}
          </dl>
          {e.files.map((f) => <p key={f} dir="ltr">{plain(f)}</p>)}
          {e.page.context && <p className="context" dir="auto">{plain(e.page.context)}</p>}
          {e.picture && <Shot load={picture} spot={e.picture.spot} alt="The page when you were asked" />}
        </section>
      );
    case "answered":
      return (
        <p className="verdict">
          {e.outcome === "allowed" && (e.lasting ? "You allowed this for the whole session." : "You allowed this once.")}
          {e.outcome === "denied" && "This was not allowed."}
          {(e.outcome === "unanswered" || e.outcome === "nobody-there") && "There was no answer yet."}
        </p>
      );
    case "passed":
      return <p>Sent {plain(e.what)} <span className="fine">({e.why})</span></p>;
    case "blocked":
      return <p className="verdict">Stopped {plain(e.what)} <span className="fine">({e.why})</span></p>;
    case "signed-in":
      return <p>{e.error ? `Signing in with the stored login did not work: ${plain(e.error)}` : "Signed in with the stored login."}</p>;
    default:
      return null;
  }
}

function Replay({ p, back }: { p: PastSession; back: () => void }) {
  const [record, setRecord] = useState<Record | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [n, setN] = useState(0);
  const list = useRef<HTMLOListElement>(null);
  useEffect(() => {
    api.pastSession(p.name).then(setRecord, (e) => setError(String(e)));
  }, [p.name]);
  useEffect(() => {
    list.current?.children[n]?.scrollIntoView({ block: "nearest" });
  }, [n]);

  const all: Moment[] = record ? moments(record.entries) : [];
  const now = all[n];
  const go = (to: number) => setN(Math.min(Math.max(to, 0), Math.max(all.length - 1, 0)));
  const keys = (e: KeyboardEvent) => {
    const by = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key];
    if (!by || (e.target as HTMLElement).closest("pre")) return;
    e.preventDefault();
    go(n + by);
  };
  return (
    <div className="live replay" onKeyDown={keys}>
      <header>
        <button onClick={back}>Back</button>
        <div>
          <h1>{who(p)}</h1>
          <p className="fine">{since(p.at)}{p.goal && <> · “{plain(p.goal)}”</>}</p>
        </div>
        <button disabled={n === 0} onClick={() => go(n - 1)}>Previous</button>
        <button className="primary" disabled={n >= all.length - 1} onClick={() => go(n + 1)}>Next</button>
      </header>
      {error && <p className="error" role="alert">{error}</p>}
      {record && <Seal of={record.health} />}
      <div className="stage">
        <ol className="moments" ref={list}>
          {all.map((m, i) => (
            <li key={i}>
              <button className={i === n ? "item on" : "item"} aria-current={i === n} onClick={() => go(i)}>
                <time>{clock(m.at - (all[0]?.at ?? 0))}</time>
                <span>{plain(m.title)}</span>
                {m.mark && <i className={`dot ${m.mark}`} title={{ asked: "You were asked", stopped: "Something was stopped", damaged: "Changed since it was written" }[m.mark]} />}
              </button>
            </li>
          ))}
        </ol>
        <article className="moment" key={n}>
          {now && <h1 dir="auto">{plain(now.title)}</h1>}
          {now?.entries.map((e, i) => <Line key={i} e={e} picture={() => api.pastPicture(p.name, now.first + i)} />)}
        </article>
      </div>
    </div>
  );
}

export function HistoryPage({ o, refresh, wide }: { o: Overview; refresh: () => void; wide: (on: boolean) => void }) {
  const [history, setHistory] = useState<History | null>(null);
  const [open, setOpen] = useState<PastSession | null>(null);
  const [bad, setBad] = useState<Map<string, Health>>(new Map());
  const task = useTask();
  const { run } = task;
  const load = useCallback(() => void run(async () => setHistory(await api.history())), [run]);
  useEffect(() => {
    if (!o.locked) load();
  }, [o.locked, o.sessions.length, load]);
  useEffect(() => {
    wide(open !== null && !o.locked);
    return () => wide(false);
  }, [open, o.locked, wide]);

  if (o.locked) return <Unlock refresh={refresh} />;
  if (open) return <Replay p={open} back={() => setOpen(null)} />;
  const check = async () => {
    const found = await api.checkHistory();
    setBad(new Map(found));
    // Checking may have noticed something about the list as well.
    const now = await api.history();
    setHistory(now);
    const altered = found.filter(([, h]) => h.state === "altered").length;
    if (altered) throw `${altered} ${altered === 1 ? "session was" : "sessions were"} changed since ${altered === 1 ? "it was" : "they were"} written.`;
    if (now.trouble) throw "The list of sessions was changed from outside.";
    const cut = found.filter(([, h]) => h.state === "cut-short").length;
    return (
      "Nothing was changed since it was written." +
      (cut ? ` ${cut} ${cut === 1 ? "session" : "sessions"} ended without being closed, so the last steps may be missing.` : "")
    );
  };
  const clear = async () => {
    await api.clearHistory();
    setHistory(await api.history());
  };
  const all = history?.sessions ?? [];
  return (
    <>
      <h1>History</h1>
      <p className="lead">
        What agents did and saw, step by step. It is encrypted, and shows if anybody changed it.
        {o.settings.historyDays > 0
          ? ` Kept for ${o.settings.historyDays} ${o.settings.historyDays === 1 ? "day" : "days"}.`
          : " It is turned off in the settings."}
      </p>
      {history?.trouble && (
        <p className="error" role="alert">
          The list of sessions was changed from outside{history.trouble.at && `, noticed ${since(history.trouble.at)}`}:{" "}
          {history.trouble.what}. Sessions may be missing from it. This notice stays until you delete the history.
        </p>
      )}
      <Outcome of={task} />
      {history && all.length === 0 && <p className="empty">Nothing yet. Sessions of agents appear here.</p>}
      <ul className="past">
        {all.map((p) => (
          <li key={p.name}>
            <button className="item" onClick={() => setOpen(p)}>
              <span>
                {who(p)}
                <small>{plain(p.goal || hostOf(p.url ?? "")) || "no goal given"}</small>
              </span>
              <small className="when">
                {bad.has(p.name) && <b>{HEALTH[bad.get(p.name)!.state]} · </b>}
                {p.open ? "open now" : since(p.at)}
              </small>
            </button>
          </li>
        ))}
      </ul>
      {all.length > 0 && (
        <div className="row">
          <button disabled={task.busy} onClick={() => void run(check)}>Check all for changes</button>
          <Confirm ask="Delete the history of all closed sessions?" yes="Delete" disabled={task.busy} onYes={() => void run(clear)}>
            Delete history
          </Confirm>
        </div>
      )}
      {history?.cleared && <p className="fine">Last deleted {since(history.cleared[0])}.</p>}
    </>
  );
}
