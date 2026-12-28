import { type FormEvent, useState } from "react";
import { type Account, api, type Guard, type Overview } from "./api";
import { plain, since, words } from "./text";
import { Confirm, Outcome, useTask } from "./ui";

const GUARDS: [Guard, string][] = [
  ["sensitive", "Ask before sensitive steps"],
  ["every-change", "Ask before every change"],
  ["read-only", "Never change anything"],
];

type Task = ReturnType<typeof useTask>;

function Card({ a, task, blocked }: { a: Account; task: Task; blocked: boolean }) {
  const [sites, setSites] = useState<string | null>(null);
  const saveSites = async (e: FormEvent) => {
    e.preventDefault();
    if (await task.run(() => api.setSites(a.alias, words(sites ?? "")))) setSites(null);
  };
  const undo = async () =>
    (await api.undo(a.alias))
      ? `Went back to the earlier login of “${a.alias}”. Do it again to return.`
      : `There is no earlier login of “${a.alias}”.`;
  return (
    <li className="card">
      <div className="card-head">
        <h2>{plain(a.alias)}</h2>
        <span className="fine">{a.saved ? `saved ${since(a.saved)}` : "not signed in"}</span>
      </div>
      {sites === null ? (
        <p>
          Works on {a.sites.join(", ")}{" "}
          <button className="quiet" onClick={() => setSites(a.sites.join(" "))}>Change</button>
        </p>
      ) : (
        <form className="row" onSubmit={saveSites}>
          <input aria-label="Sites" autoFocus value={sites} onChange={(e) => setSites(e.target.value)} />
          <button disabled={task.busy || !words(sites).length}>Save sites</button>
          <button type="button" className="quiet" onClick={() => setSites(null)}>Cancel</button>
        </form>
      )}
      <div className="row">
        <select
          aria-label="What agents may do"
          value={a.guard}
          disabled={task.busy}
          onChange={(e) => void task.run(() => api.setGuard(a.alias, e.target.value as Guard))}
        >
          {GUARDS.map(([v, text]) => <option key={v} value={v}>{text}</option>)}
        </select>
        <button disabled={blocked} onClick={() => void task.run(() => api.signIn(a.alias))}>
          {a.saved ? "Sign in again" : "Sign in"}
        </button>
        <Confirm ask="Go back to the login from before it last changed?" yes="Go back" disabled={blocked} onYes={() => void task.run(undo)}>
          Undo last change
        </Confirm>
        <Confirm ask="Delete it and its login?" yes="Delete" disabled={blocked} onYes={() => void task.run(() => api.remove(a.alias))}>
          Remove
        </Confirm>
      </div>
    </li>
  );
}

function Add({ task, blocked }: { task: Task; blocked: boolean }) {
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [sites, setSites] = useState("");
  const add = async (e: FormEvent) => {
    e.preventDefault();
    const address = /^[a-z]+:\/\//i.test(url.trim()) ? url : `https://${url.trim()}`;
    if (await task.run(() => api.addAccount(name, address, words(sites)))) {
      setName("");
      setUrl("");
      setSites("");
    }
  };
  return (
    <form className="card add" onSubmit={add}>
      <h2>Add an account</h2>
      <label>
        Name the agent will use
        <input required value={name} placeholder="github-work" onChange={(e) => setName(e.target.value)} />
      </label>
      <label>
        Address of the site
        <input required value={url} placeholder="github.com" onChange={(e) => setUrl(e.target.value)} />
      </label>
      <label>
        Sites it may be used on, if there is more than one
        <input value={sites} placeholder="example.com, example.org" onChange={(e) => setSites(e.target.value)} />
      </label>
      <button className="primary" disabled={blocked}>Open a window to sign in</button>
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

export function Accounts({ o, refresh }: { o: Overview; refresh: () => void }) {
  const inner = useTask();
  const task = {
    ...inner,
    run: async (f: () => Promise<string | void>) => {
      const ok = await inner.run(f);
      refresh();
      return ok;
    },
  };
  if (o.locked) return <Unlock refresh={refresh} />;
  const blocked = task.busy || o.signingIn !== null;
  return (
    <>
      <h1>Accounts</h1>
      <p className="lead">
        Agents use these by name. They never see a password, cookie or token.
      </p>
      {o.signingIn !== null && (
        <div className="notice">
          Sign in to “{plain(o.signingIn)}” in the browser window, then save.
          <button className="primary" onClick={() => void api.finishSignIn(true)}>Save login</button>
          <button onClick={() => void api.finishSignIn(false)}>Cancel</button>
        </div>
      )}
      <Outcome of={task} />
      <ul className="cards">
        {o.accounts.map((a) => <Card key={a.alias} a={a} task={task} blocked={blocked} />)}
      </ul>
      <Add task={task} blocked={blocked} />
    </>
  );
}
