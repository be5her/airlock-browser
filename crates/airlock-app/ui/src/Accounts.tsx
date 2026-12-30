import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { type AccountFilters, ALL_ACCOUNTS, type Known, know, lastOwn, needsYou, pick, type StateFilter } from "./known";
import { type Account, api, type Guard, type Overview } from "./api";
import type { Go } from "./go";
import { dayName, plain, since, timeOf, words } from "./text";
import { arrows, Confirm, Marked, Outcome, Search, useTask } from "./ui";
import type { Past } from "./usePast";

/** What agents may do in an account, as the user chooses it. */
export const GUARDS: { [g in Guard]: { name: string; short: string; about: string } } = {
  sensitive: {
    name: "Ask before sensitive steps",
    short: "asks when sensitive",
    about: "Agents work freely, but you are asked before they pay, delete, send or publish, upload, sign out, give access or change security.",
  },
  "every-change": {
    name: "Ask before every change",
    short: "asks before changes",
    about: "You are also asked before anything else is saved or changed on its sites while an agent works. Expect many questions.",
  },
  "read-only": {
    name: "Only look, never change anything",
    short: "only looks",
    about: "Agents can read. Whatever would change something is stopped, and you are not asked.",
  },
};

type Task = ReturnType<typeof useTask>;

function StoredLogin({ a, task, close }: { a: Account; task: Task; close: () => void }) {
  const [url, setUrl] = useState(a.home);
  const [user, setUser] = useState("");
  const [password, setPassword] = useState("");
  const [totp, setTotp] = useState("");
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const login = { url, user, password, totp: totp.trim() || null };
    if (await task.run(() => api.setLogin(a.alias, login))) close();
  };
  return (
    <form className="stored" onSubmit={save}>
      <p className="fine">
        When the site signs the account out, Airlock opens this page and enters it there, and on no
        page that an agent chose. Agents never see it.
      </p>
      <label>
        Page that asks for the login
        <input required type="url" spellCheck={false} value={url} onChange={(e) => setUrl(e.target.value)} />
      </label>
      <label>
        Name or email
        <input required autoFocus autoComplete="off" spellCheck={false} value={user} onChange={(e) => setUser(e.target.value)} />
      </label>
      <label>
        Password
        <input required type="password" autoComplete="off" value={password} onChange={(e) => setPassword(e.target.value)} />
      </label>
      <label>
        Setup key of the authenticator app, if the site wants a code
        <input type="password" autoComplete="off" value={totp} onChange={(e) => setTotp(e.target.value)} />
      </label>
      <div className="row">
        <button className="primary" disabled={task.busy}>Store</button>
        <button type="button" className="quiet" onClick={close}>Cancel</button>
      </div>
    </form>
  );
}

const STATE = {
  "in-use": { dot: "busy", text: "In use now" },
  expired: { dot: "asks", text: "Login seems expired" },
  "signed-out": { dot: "asks", text: "Not signed in yet" },
  ready: { dot: "good", text: "Signed in" },
};

function Sites({ a, task }: { a: Account; task: Task }) {
  const [sites, setSites] = useState<string | null>(null);
  const save = async (e: FormEvent) => {
    e.preventDefault();
    if (await task.run(() => api.setSites(a.alias, words(sites ?? "")))) setSites(null);
  };
  if (sites === null)
    return (
      <p>
        {a.sites.join(", ")}{" "}
        <button className="quiet" onClick={() => setSites(a.sites.join(" "))}>Change</button>
      </p>
    );
  return (
    <form className="row" onSubmit={save}>
      <input aria-label="Sites" autoFocus value={sites} onChange={(e) => setSites(e.target.value)} />
      <button disabled={task.busy || !words(sites).length}>Save sites</button>
      <button type="button" className="quiet" onClick={() => setSites(null)}>Cancel</button>
    </form>
  );
}

function Mode({ a, task }: { a: Account; task: Task }) {
  return (
    <fieldset className="modes" disabled={task.busy}>
      <legend>What agents may do</legend>
      {(Object.keys(GUARDS) as Guard[]).map((g) => (
        <label key={g} className={a.guard === g ? "mode on" : "mode"}>
          <input
            type="radio"
            name={`mode ${a.alias}`}
            checked={a.guard === g}
            onChange={() => void task.run(() => api.setGuard(a.alias, g))}
          />
          <span><strong>{GUARDS[g].name}</strong> <small>{GUARDS[g].about}</small></span>
        </label>
      ))}
    </fieldset>
  );
}

function Part({ title, children }: { title: string; children: ReactNode }) {
  return <section><h3>{title}</h3>{children}</section>;
}

function Details({ k, task, blocked, go }: { k: Known; task: Task; blocked: boolean; go: Go }) {
  const { a, past } = k;
  const [storing, setStoring] = useState(false);
  const undo = async () =>
    (await api.undo(a.alias))
      ? `Went back to the earlier login of “${a.alias}”. Do it again to return.`
      : `There is no earlier login of “${a.alias}”.`;
  // An open session holds the account.
  const off = blocked || k.session !== null;
  return (
    <div className="details">
      <Mode a={a} task={task} />
      <Part title="Sites agents can open with it, subdomains included"><Sites a={a} task={task} /></Part>
      <Part title="When the login expires">
        {storing ? (
          <StoredLogin a={a} task={task} close={() => setStoring(false)} />
        ) : a.login ? (
          <div className="row">
            Airlock signs in by itself on {a.login}, with the password you stored.
            <button className="quiet" onClick={() => setStoring(true)}>Change</button>
            <Confirm
              ask="Forget the stored name and password?"
              about="You sign in yourself when the login expires. The present login stays."
              yes="Forget"
              disabled={task.busy}
              onYes={() => void task.run(() => api.forgetLogin(a.alias))}
            >
              Forget
            </Confirm>
          </div>
        ) : (
          <p>
            You sign in again yourself.{" "}
            <button className="quiet" onClick={() => setStoring(true)}>Store the password instead</button>
          </p>
        )}
      </Part>
      <Part title="Latest sessions">
        {past.length === 0 && <p className="fine">None in the history.</p>}
        <ul className="recent">
          {past.slice(0, 3).map((p) => (
            <li key={p.name}>
              <button className="quiet" onClick={() => go.past(p)}>
                {dayName(p.at * 1000)}, {timeOf(p.at * 1000)}
              </button>
              <span className="fine">{p.goal ? `“${plain(p.goal)}”` : "no goal given"}{p.copy && " · read-only copy"}{p.open && " · open now"}</span>
            </li>
          ))}
        </ul>
        {past.length > 3 && <button onClick={() => go.history({ account: `is:${a.alias}` })}>All {past.length} in the history</button>}
      </Part>
      <Part title="Login">
        <p className="fine">
          {a.saved ? `Last saved ${since(a.saved)}. ` : "There is none yet. "}
          {k.session && "End the session that uses it to change this."}
        </p>
        <div className="row">
          <button disabled={off} onClick={() => void task.run(() => signIn(a.alias))}>
            {a.saved ? "Sign in again" : "Sign in"}
          </button>
          {a.saved && (
            <Confirm
              ask="Go back to the earlier login?"
              about="It is the one from before the last session or sign-in changed it. You can return the same way."
              yes="Go back"
              no="Stay"
              disabled={off}
              onYes={() => void task.run(undo)}
            >
              Go back to the earlier login
            </Confirm>
          )}
          <Confirm
            ask={`Remove “${plain(a.alias)}” from Airlock?`}
            about="Its login and stored password are deleted from this computer for good, and agents cannot use it any more. Your account on the site stays as it is, and so does the history."
            yes="Remove it"
            disabled={off}
            onYes={() => void task.run(async () => {
              await api.remove(a.alias);
              return `Removed “${a.alias}”.`;
            })}
          >
            Remove account
          </Confirm>
        </div>
      </Part>
    </div>
  );
}

const cancelled = (what: string) => (e: unknown) => {
  if (String(e) === "Cancelled") return what;
  throw e;
};
const signIn = (name: string) => api.signIn(name).catch(cancelled("Cancelled. The login is as it was before."));

function Row({ k, open, toggle, found, task, blocked, go }: {
  k: Known;
  open: boolean;
  toggle: () => void;
  found: string[];
  task: Task;
  blocked: boolean;
  go: Go;
}) {
  const { a, state, session, copies } = k;
  const id = `account ${a.alias}`.replace(/\s/g, "-");
  const used = session ? null : k.used === null ? "no use recorded" : `used ${since(k.used)}`;
  return (
    <li className={open ? "account open" : "account"}>
      <div className="account-row">
        <button className="account-name" data-row aria-expanded={open} aria-controls={id} onClick={toggle}>
          <i className="chevron" />
          <i className={`dot ${STATE[state].dot}`} />
          <span>
            <strong><Marked text={plain(a.alias)} words={found} /></strong>
            <small><Marked text={a.sites.join(", ")} words={found} /></small>
          </span>
          <span className="account-state">
            <span className={needsYou(k) ? "warn" : ""}>{STATE[state].text}</span>
            <small>{[used, GUARDS[a.guard].short].filter(Boolean).join(" · ")}</small>
          </span>
        </button>
        {session && <button onClick={() => go.session(session.id)}>Watch</button>}
        {needsYou(k) && (
          <button className="primary" disabled={blocked} onClick={() => void task.run(() => signIn(a.alias))}>
            {state === "expired" ? "Sign in again" : "Sign in"}
          </button>
        )}
      </div>
      {copies.length > 0 && (
        <p className="copies fine">
          Read-only copies open now:{" "}
          {copies.map((s, i) => (
            <button key={s.id} className="quiet" onClick={() => go.session(s.id)}>{plain(s.goal) || `copy ${i + 1}`}</button>
          ))}
        </p>
      )}
      {open && <div id={id}><Details k={k} task={task} blocked={blocked} go={go} /></div>}
    </li>
  );
}

function Add({ task, blocked, close }: { task: Task; blocked: boolean; close?: () => void }) {
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [sites, setSites] = useState("");
  const add = async (e: FormEvent) => {
    e.preventDefault();
    const address = /^[a-z]+:\/\//i.test(url.trim()) ? url : `https://${url.trim()}`;
    let added = true;
    const done = await task.run(() =>
      api.addAccount(name, address, words(sites)).catch((e) => {
        added = false;
        return cancelled("Cancelled. No account was added.")(e);
      }),
    );
    if (!done || !added) return;
    setName("");
    setUrl("");
    setSites("");
    close?.();
  };
  return (
    <form className="card add" onSubmit={add}>
      <h2>Add an account</h2>
      <p className="fine">
        A browser window opens where you sign in yourself. No agent is connected to it. When you are signed in, come
        back here and press Save login.
      </p>
      <label>
        Name the agent will use
        <input required autoFocus={!!close} value={name} placeholder="github-work" onChange={(e) => setName(e.target.value)} />
      </label>
      <label>
        Address of the site
        <input required value={url} placeholder="github.com" onChange={(e) => setUrl(e.target.value)} />
      </label>
      <label>
        Sites it may be used on, if there is more than one
        <input value={sites} placeholder="example.com, example.org" onChange={(e) => setSites(e.target.value)} />
      </label>
      <div className="row">
        <button className="primary" disabled={blocked}>Open a window to sign in</button>
        {close && <button type="button" className="quiet" onClick={close}>Cancel</button>}
      </div>
    </form>
  );
}

export function Unlock({ refresh }: { refresh: () => void }) {
  const [pass, setPass] = useState("");
  const task = useTask();
  const unlock = async (e: FormEvent) => {
    e.preventDefault();
    if (await task.run(() => api.unlock(pass))) refresh();
    setPass("");
  };
  return (
    <form className="card add" onSubmit={unlock}>
      <h2>Your accounts are locked</h2>
      <label>
        Passphrase
        <input type="password" autoFocus autoComplete="off" value={pass} onChange={(e) => setPass(e.target.value)} />
      </label>
      <button className="primary" disabled={task.busy || !pass}>{task.busy ? "Unlocking…" : "Unlock"}</button>
      <Outcome of={task} />
    </form>
  );
}

function FirstRun({ task, blocked, go }: { task: Task; blocked: boolean; go: Go }) {
  return (
    <>
      <h1>Welcome to Airlock</h1>
      <p className="lead">
        Agents work on websites here, in accounts you choose, without ever seeing a password. You are asked before they
        do something serious.
      </p>
      <Outcome of={task} />
      <ol className="first">
        <li>
          <Add task={task} blocked={blocked} />
        </li>
        <li className="card">
          <h2>Connect your agent</h2>
          <p>The settings show a line to copy, for Claude Code or any other MCP client.</p>
          <button onClick={() => go.to("settings")}>Show the line</button>
        </li>
        <li className="card">
          <h2>Ask it to do something</h2>
          <p>
            For example: “Use Airlock with my github-work account and list my open pull requests.” You can watch it here,
            and look up later what it did.
          </p>
        </li>
      </ol>
    </>
  );
}

const STATE_FILTERS: [StateFilter, string][] = [
  ["", "All"],
  ["needs-you", "Need you to sign in"],
  ["in-use", "In use now"],
  ["ready", "Signed in"],
  ["unused", "Never used"],
];

export interface AccountsView {
  filters: AccountFilters;
  /** Name of the account that shows its details. */
  open: string | null;
}

function List({ o, past, task, go, view, setView }: {
  o: Overview;
  past: Past;
  task: Task;
  go: Go;
  view: AccountsView;
  setView: (v: AccountsView) => void;
}) {
  const [adding, setAdding] = useState(false);
  const list = useRef<HTMLUListElement>(null);
  const sessions = past.history?.sessions ?? [];
  const all = o.accounts.map((a) => know(a, o.sessions, sessions, past.digests));
  // Whether a login has expired shows in the last session that used it.
  const lasts = all.flatMap((k) => lastOwn(k.past)?.name ?? []).join();
  const { want } = past;
  useEffect(() => {
    if (lasts) want(lasts.split(","));
  }, [lasts, want]);
  // When another page led here.
  const shown = useRef(view.open);
  useEffect(() => {
    if (shown.current) list.current?.querySelector(".account.open")?.scrollIntoView({ block: "center" });
  }, []);

  const blocked = task.busy || o.signingIn !== null;
  if (all.length === 0) return <FirstRun task={task} blocked={blocked} go={go} />;
  const f = view.filters;
  const set = (some: Partial<AccountFilters>) => setView({ ...view, filters: { ...f, ...some } });
  const seen = pick(all, f);
  const found = f.query.toLowerCase().split(/\s+/).filter(Boolean);
  const many = all.length > 5;
  return (
    <>
      <div className="title">
        <div>
          <h1>Accounts</h1>
          <p className="lead">Agents use these by name. They never see a password, cookie or token.</p>
        </div>
        {!adding && <button className="primary" onClick={() => setAdding(true)}>Add an account</button>}
      </div>
      <Outcome of={task} />
      {adding && <Add task={task} blocked={blocked} close={() => setAdding(false)} />}
      {(many || f.query || f.guard) && (
        <div className="filters" role="search">
          <Search label="Search names and sites" value={f.query} set={(query) => set({ query })} />
          <select aria-label="What agents may do" value={f.guard} onChange={(e) => set({ guard: e.target.value as Guard | "" })}>
            <option value="">Any mode</option>
            {(Object.keys(GUARDS) as Guard[]).map((g) => <option key={g} value={g}>{GUARDS[g].name}</option>)}
          </select>
          <select aria-label="Order" value={f.order} onChange={(e) => set({ order: e.target.value as AccountFilters["order"] })}>
            <option value="name">By name</option>
            <option value="used">Last used first</option>
          </select>
        </div>
      )}
      {(many || f.state) && (
        <div className="tabs-row" role="group" aria-label="Show">
          {STATE_FILTERS.map(([state, text]) => {
            const n = pick(all, { ...f, state }).length;
            return (
              <button key={state} className={f.state === state ? "pill on" : "pill"} aria-pressed={f.state === state} disabled={!n && f.state !== state} onClick={() => set({ state })}>
                {text} <small>{n}</small>
              </button>
            );
          })}
        </div>
      )}
      {seen.length === 0 && (
        <div className="empty">
          <p>No account fits.</p>
          <button onClick={() => set({ ...ALL_ACCOUNTS, order: f.order })}>Show all {all.length}</button>
        </div>
      )}
      <ul className="accounts" ref={list} onKeyDown={arrows}>
        {seen.map((k) => (
          <Row
            key={k.a.alias}
            k={k}
            open={view.open === k.a.alias}
            toggle={() => setView({ ...view, open: view.open === k.a.alias ? null : k.a.alias })}
            found={found}
            task={task}
            blocked={blocked}
            go={go}
          />
        ))}
      </ul>
    </>
  );
}

export function Accounts(p: Parameters<typeof List>[0] & { refresh: () => void }) {
  return p.o.locked ? <Unlock refresh={p.refresh} /> : <List {...p} />;
}
