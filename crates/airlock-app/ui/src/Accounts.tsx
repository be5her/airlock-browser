import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { type Account, api, type Guard, type Overview } from "./api";
import type { Go } from "./go";
import { Disc, Icon } from "./icons";
import { type AccountFilters, ALL_ACCOUNTS, type Known, know, lastOwn, needsYou, pick, type StateFilter } from "./known";
import { address, siteOf } from "./draft";
import { plain, searchWords, shortDay, since, timeOf, words } from "./text";
import {
  ALL_GUARDS, arrows, Bars, Btn, Field, GUARDS, Latitude, Link, Marked, Outcome, Pick, Search, Secret, Seg, Tag, type Task,
  useAsking, useMedia,
} from "./ui";
import type { Past } from "./usePast";
import { count, listOf, rich, t, type Text } from "./i18n";

const cancelled = (what: string) => (e: unknown) => {
  if (String(e) === "Cancelled") return what;
  throw e;
};
const signIn = (name: string) => api.signIn(name).catch(cancelled(t("Cancelled. The login is as it was before.")));

/** What is wrong with a setup key, as far as that can be seen. */
function wrongKey(key: string): string | null {
  // Some sites show the whole address that is in the QR code.
  if (!key.trim() || key.trim().startsWith("otpauth:")) return null;
  const bad = /[^a-z2-7\s=-]/i.exec(key)?.[0];
  if (!bad) return null;
  const meant = { "0": t("Did you mean the letter O?"), "1": t("Did you mean the letter I?"), "8": t("Did you mean the letter B?") }[bad];
  return `${t("A setup key has no “{sign}”.", { sign: bad })} ${meant ?? ""}`.trim();
}

function StoredLogin({ a, task, close }: { a: Account; task: Task; close: () => void }) {
  const [url, setUrl] = useState(a.home);
  const [user, setUser] = useState("");
  const [password, setPassword] = useState("");
  const [totp, setTotp] = useState("");
  const wrong = wrongKey(totp);
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const login = { url, user, password, totp: totp.trim() || null };
    if (await task.run(() => api.setLogin(a.alias, login))) close();
  };
  return (
    <form className="col gap14" onSubmit={save}>
      <h3 className="h3">{t("Store the login")}</h3>
      <p className="m2">
        {t("When the site signs the account out, Airlock opens this page and enters the login there, and on no other site. Agents cannot read any of it.")}
      </p>
      <Field name={t("Sign-in page")}>
        <span className="in mono"><input required type="url" dir="ltr" spellCheck={false} value={url} onChange={(e) => setUrl(e.target.value)} /></span>
      </Field>
      <Field name={t("Name or email")}>
        <span className="in"><input required autoFocus autoComplete="off" spellCheck={false} value={user} onChange={(e) => setUser(e.target.value)} /></span>
      </Field>
      <Field name={t("Password")}><Secret required value={password} set={setPassword} /></Field>
      <Field
        name={t("Setup key of the authenticator app")} optional error={wrong}
        about={t("The long key a site shows beside the QR code. Without it, you are asked for each code.")}
      >
        <Secret value={totp} set={setTotp} />
      </Field>
      <div className="row">
        <Btn kind="pri" icon="lock" type="submit" disabled={task.busy}>{t("Store it")}</Btn>
        <Btn kind="qt" onClick={close}>{t("Cancel")}</Btn>
      </div>
    </form>
  );
}

const State = ({ k }: { k: Known }) =>
  ({
    "in-use": <Tag kind="ok" icon="agent">{t("In use now")}</Tag>,
    expired: <Tag kind="warn" icon="warn">{t("Login seems expired")}</Tag>,
    "signed-out": <Tag kind="out" icon="key">{t("Not signed in yet")}</Tag>,
    ready: <Tag kind="pl" icon="ok">{t("Signed in")}</Tag>,
  })[k.state];

/** Names of hosts, to which more can be added. */
export function SiteTags({ sites, set, busy, add: what = t("Add a site") }: {
  sites: string[];
  set: (sites: string[]) => void;
  busy?: boolean;
  add?: string;
}) {
  const [draft, setDraft] = useState("");
  const add = () => {
    const more = words(draft).filter((s) => !sites.includes(s));
    if (more.length) set([...sites, ...more]);
    setDraft("");
  };
  return (
    <div className="in tags">
      {sites.map((s) => (
        <span key={s} className="tag mono">
          <Icon name="globe" /><bdi>{plain(s)}</bdi>
          <button type="button" aria-label={t("Leave out {s}", { s: plain(s) })} disabled={busy} onClick={() => set(sites.filter((x) => x !== s))}><Icon name="x" /></button>
        </span>
      ))}
      <input
        aria-label={what}
        placeholder={what}
        spellCheck={false}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={add}
        onKeyDown={(e) => {
          if (e.key !== "Enter" || !draft.trim()) return;
          e.preventDefault();
          add();
        }}
      />
    </div>
  );
}

function Sites({ a, task }: { a: Account; task: Task }) {
  const [sites, setSites] = useState<string[] | null>(null);
  if (!sites)
    return (
      <section>
        <div className="row"><h3 className="h3 grow">{t("Works on")}</h3><Link onClick={() => setSites(a.sites)}>{t("Change")}</Link></div>
        <p className="mono">{listOf(a.sites.map(plain))} <span className="m">{a.sites.length > 1 ? t("and everything under them") : t("and everything under it")}</span></p>
      </section>
    );
  return (
    <section className="col">
      <h3 className="h3">{t("Works on")}</h3>
      <SiteTags sites={sites} set={setSites} busy={task.busy} />
      <div className="row">
        <Btn
          kind={sites.length ? "pri sm" : "off sm"} disabled={task.busy || !sites.length}
          onClick={() => void task.run(() => api.setSites(a.alias, sites)).then((ok) => ok && setSites(null))}
        >
          {t("Save the sites")}
        </Btn>
        <Btn kind="qt sm" onClick={() => setSites(null)}>{t("Cancel")}</Btn>
      </div>
    </section>
  );
}

function Details({ k, task, blocked, go, close }: { k: Known; task: Task; blocked: boolean; go: Go; close: () => void }) {
  const { a, past, session, copies } = k;
  const [storing, setStoring] = useState(false);
  const [asking, ask] = useAsking();
  // An open session holds the account.
  const off = blocked || session !== null;
  const undo = () => ask({
    title: t("Go back to the earlier login?"),
    about: <p>{t("It is the one from before the last session or sign-in changed it. You can return the same way.")}</p>,
    yes: t("Go back"), no: t("Stay"), mild: true, icon: "again",
    onYes: () => void task.run(async () =>
      (await api.undo(a.alias))
        ? t("Went back to the earlier login of “{name}”. Do it again to return.", { name: a.alias })
        : t("There is no earlier login of “{name}”.", { name: a.alias })),
  });
  const forget = () => ask({
    title: t("Forget the stored login?"),
    about: <p>{t("The stored name and password are deleted. You sign in yourself when the login expires. The present login stays.")}</p>,
    yes: t("Forget it"), no: t("Keep it"), icon: "del",
    onYes: () => void task.run(() => api.forgetLogin(a.alias)),
  });
  const remove = () => ask({
    title: t("Remove {name}?", { name: plain(a.alias) }),
    about: (
      <>
        <p>{t("Airlock deletes the login and the stored password from this computer for good. Agents can no longer use the account.")}</p>
        <p className="m2">{t("Your account on the site stays as it is, and so does the history.")}</p>
      </>
    ),
    yes: t("Remove account"), no: t("Keep it"), icon: "del",
    onYes: () => void task.run(async () => {
      await api.remove(a.alias);
      close();
      return t("Removed “{name}”.", { name: a.alias });
    }),
  });
  return (
    <aside className="side" aria-label={t("Account {name}", { name: plain(a.alias) })} onKeyDown={(e) => e.key === "Escape" && close()}>
      <header className="row">
        <Disc of={siteOf(a)} />
        <h2 className="h2 el grow" title={plain(a.alias)}>{plain(a.alias)}</h2>
        <State k={k} />
        <Btn kind="sm qt" icon="x" label={t("Close")} onClick={close} />
      </header>
      <div className="scroll col">
        <Outcome of={task} />
        {storing ? <StoredLogin a={a} task={task} close={() => setStoring(false)} /> : (
          <>
            <section>
              <h3 className="h3">{t("What agents may do")}</h3>
              <Latitude value={a.guard} disabled={task.busy} set={(g) => void task.run(() => api.setGuard(a.alias, g))} />
              <p className="s m2">{GUARDS[a.guard].about}</p>
            </section>
            <Sites key={a.alias} a={a} task={task} />
            <section>
              <div className="row">
                <h3 className="h3 grow">{t("When the login expires")}</h3>
                {a.login && <><Link onClick={() => setStoring(true)}>{t("Change")}</Link><Link onClick={forget}>{t("Forget")}</Link></>}
              </div>
              {a.login ? (
                <p className="m2">{rich("Airlock signs in by itself on <b>{site}</b>, with the password you stored.", { site: plain(a.login) })}</p>
              ) : (
                <p className="m2">{t("You sign in again yourself.")} <Link onClick={() => setStoring(true)}>{t("Store the password instead")}</Link></p>
              )}
            </section>
            {(session || copies.length > 0) && (
              <section>
                <h3 className="h3">{t("Open now")}</h3>
                {[...(session ? [session] : []), ...copies].map((s, i) => (
                  <button key={s.id} type="button" className="line" onClick={() => go.run(s.task ? `t:${s.task}` : `s:${s.id}`)}>
                    <Icon name="eye" /><b className="grow el" dir="auto">{plain(s.goal) || t("Session {i}", { i: i + 1 })}</b>
                    {s.copy && <span className="s m2">{t("read-only copy")}</span>}
                  </button>
                ))}
              </section>
            )}
            <section>
              <div className="row">
                <h3 className="h3 grow">{t("Latest sessions")}</h3>
                {past.length > 3 && <Link onClick={() => go.history({ account: `is:${a.alias}` })}>{t("All {n}", { n: past.length })}</Link>}
              </div>
              {past.length === 0 && <p className="s m2">{t("None in the history.")}</p>}
              {past.slice(0, 3).map((p) => (
                <button key={p.name} type="button" className="line" onClick={() => go.past(p)}>
                  <span className="s m2 when">{shortDay(p.at * 1000)}, {timeOf(p.at * 1000)}</span>
                  <b className="grow el" dir="auto">{plain(p.goal) || t("No goal given")}</b>
                </button>
              ))}
            </section>
            <span className="sp" />
            <p className="s m2">
              {a.saved ? t("Login last saved {saved}.", { saved: since(a.saved) }) : t("There is no login yet.")}
              {session && ` ${t("End the session that uses it to change it.")}`}
            </p>
            <div className="row wrap">
              <Btn kind="pri" icon="play" onClick={() => go.use(a.alias)}>{t("Use in a task")}</Btn>
              <Btn icon="key" disabled={off} onClick={() => void task.run(() => signIn(a.alias))}>{a.saved ? t("Sign in again") : t("Sign in")}</Btn>
            </div>
            <div className="hr" />
            <div className="row wrap s">
              {a.saved && <Link disabled={off} onClick={undo}>{t("Go back to the earlier login")}</Link>}
              <span className="sp" />
              <Link danger disabled={off} onClick={remove}>{t("Remove account…")}</Link>
            </div>
          </>
        )}
      </div>
      {asking}
    </aside>
  );
}

const Step = ({ n, now, done, children }: { n: number; now: boolean; done: boolean; children: ReactNode }) => (
  <li aria-current={now ? "step" : undefined} className={now ? "now" : done ? "done" : ""}><i>{done ? <Icon name="ok" /> : n}</i>{children}</li>
);

/** Signing in goes on in a window of the browser, where no agent is. */
export function SigningIn({ name, isNew, finish }: { name: string; isNew: boolean; finish: (save: boolean) => void }) {
  return (
    <div className="page narrow">
      <h1 className="h1">{isNew ? t("Add an account") : t("Sign in to {name}", { name: plain(name) })}</h1>
      <ol className="steps">
        <Step n={1} now={false} done>{plain(name)}</Step>
        <Step n={2} now done={false}>{t("You sign in")}</Step>
        <Step n={3} now={false} done={false}>{t("Save")}</Step>
      </ol>
      <div className="plate pad signing">
        <div className="window" aria-hidden="true"><Icon name="lock" /><i /><i /><b /></div>
        <div className="col">
          <div><Tag kind="you" icon="hand">{t("Only you are in this window")}</Tag></div>
          <h2 className="h2">{t("Sign in in the browser window that just opened")}</h2>
          <p className="m2">
            {t("Take your time with codes and questions. No agent can see that window. When you are signed in, come back here.")}
          </p>
        </div>
      </div>
      <div className="row wrap">
        <Btn kind="pri lg" icon="lock" onClick={() => finish(true)}>{t("Save login")}</Btn>
        <Btn kind="lg" onClick={() => finish(false)}>{t("Cancel")}</Btn>
        <span className="sp" />
        <span className="s m2">{t("Saved encrypted on this computer.")}</span>
      </div>
    </div>
  );
}

function Add({ task, blocked, close, taken }: { task: Task; blocked: boolean; close: () => void; taken: string[] }) {
  const [name, setName] = useState("");
  const [named, setNamed] = useState(false);
  const [url, setUrl] = useState("");
  const [sites, setSites] = useState<string[]>([]);
  const [guard, setGuard] = useState<Guard>("sensitive");
  const full = address(url);
  const twice = taken.some((t) => t.toLowerCase() === name.trim().toLowerCase());
  const add = async (e: FormEvent) => {
    e.preventDefault();
    if (!full) return;
    let added = true;
    const done = await task.run(async () => {
      const host = new URL(full).hostname;
      // The first site is the one it signs in at.
      const all = sites.length ? [host, ...sites.filter((s) => s !== host)] : [];
      const said = await api.addAccount(name.trim(), full, all).catch((e) => {
        added = false;
        return cancelled(t("Cancelled. No account was added."))(e);
      });
      if (added && guard !== "sensitive") await api.setGuard(name.trim(), guard);
      return said;
    });
    if (done && added) close();
  };
  // Most people call it after the site.
  const typeUrl = (v: string) => {
    setUrl(v);
    const host = address(v) && new URL(address(v)!).hostname.replace(/^www\./, "");
    if (!named) setName(host && host.includes(".") ? host.split(".")[0]! : "");
  };
  return (
    <form className="page narrow" onSubmit={add}>
      <h1 className="h1">{t("Add an account")}</h1>
      <ol className="steps">
        <Step n={1} now done={false}>{t("Which site")}</Step>
        <Step n={2} now={false} done={false}>{t("You sign in")}</Step>
        <Step n={3} now={false} done={false}>{t("Save")}</Step>
      </ol>
      <Outcome of={task} />
      <Field name={t("Address of the site")}>
        <span className="in mono big"><input required autoFocus dir="ltr" spellCheck={false} value={url} placeholder="github.com" onChange={(e) => typeUrl(e.target.value)} /></span>
      </Field>
      <Field
        name={t("Name for agents")} error={twice && t("There is an account with this name already.")}
        about={t("Agents and you use this name, for example “with github-work”.")}
      >
        <span className="in"><input required spellCheck={false} value={name} placeholder="github-work" onChange={(e) => { setNamed(e.target.value !== ""); setName(e.target.value); }} /></span>
      </Field>
      <div className="fld">
        <span>{t("Further sites it needs")} <i>{t("optional")}</i></span>
        <SiteTags sites={sites} set={setSites} />
        <small>{t("For example a sign-in or payment site. The account works nowhere else.")}</small>
      </div>
      <div className="fld"><span>{t("What agents may do")}</span><Latitude value={guard} set={setGuard} /></div>
      <div className="row">
        <Btn kind={blocked || twice || !full ? "off lg" : "pri lg"} icon="ext" type="submit" disabled={blocked || twice || !full}>{t("Open the sign-in window")}</Btn>
        <Btn kind="qt lg" onClick={close}>{t("Cancel")}</Btn>
      </div>
    </form>
  );
}

const STATE_FILTERS: [StateFilter, Text][] = [
  ["", "All"], ["in-use", "In use"], ["needs-you", "Need sign-in"], ["ready", "Signed in"], ["unused", "Never used"],
];

export interface AccountsView {
  filters: AccountFilters;
  /** Name of the account that shows its details. */
  open: string | null;
  /** A new one is being added. */
  adding: boolean;
}
export const ACCOUNTS: AccountsView = { filters: ALL_ACCOUNTS, open: null, adding: false };

const used = (k: Known) => (k.session ? t("now") : k.used === null ? t("never") : since(k.used));
const sitesOf = (a: Account) => a.sites.length > 1 ? t("{what} and {n} more", { what: a.sites[0]!, n: a.sites.length - 1 }) : a.sites[0]!;

export function Accounts({ o, past, task, go, view, setView }: {
  o: Overview;
  past: Past;
  /** Signing in goes on while another page is open. */
  task: Task;
  go: Go;
  view: AccountsView;
  setView: (v: AccountsView) => void;
}) {
  const list = useRef<HTMLDivElement>(null);
  const small = useMedia("(max-width: 959px)");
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
    if (shown.current) list.current?.querySelector("[aria-current=true]")?.scrollIntoView({ block: "center" });
  }, []);

  const blocked = task.busy || o.signingIn !== null;
  const signing = o.signingIn !== null && (
    <SigningIn name={o.signingIn} isNew={!o.accounts.some((a) => a.alias === o.signingIn)} finish={(save) => void api.finishSignIn(save)} />
  );
  if (view.adding)
    return (
      <>
        {signing}
        {/* What was typed is still there if the user changes their mind. */}
        <div hidden={signing !== false}>
          <Add task={task} blocked={blocked} taken={o.accounts.map((a) => a.alias)} close={() => setView({ ...view, adding: false })} />
        </div>
      </>
    );
  if (signing) return signing;
  const add = () => setView({ ...view, adding: true, open: null });
  if (all.length === 0)
    return (
      <div className="page center">
        <Outcome of={task} />
        <div className="doors" aria-hidden="true">{[1, 2, 3].map((i) => <span key={i}><Icon name="key" /></span>)}</div>
        <h1 className="h2">{t("No accounts yet")}</h1>
        <p className="m2">
          {t("Add one so that agents can work where you are signed in: your shop, your mail, your invoices. You sign in yourself, once. Agents only learn its name.")}
        </p>
        <Btn kind="pri lg" icon="plus" onClick={add}>{t("Add an account")}</Btn>
        <p className="s m2">{t("Agents can also work without one, signed in nowhere.")}</p>
      </div>
    );
  const f = view.filters;
  const set = (some: Partial<AccountFilters>) => setView({ ...view, filters: { ...f, ...some } });
  const seen = pick(all, f);
  const found = searchWords(f.query);
  const open = all.find((k) => k.a.alias === view.open);
  const show = (k: Known) => setView({ ...view, open: view.open === k.a.alias ? null : k.a.alias });
  const many = all.length > 5 || f.query !== "" || f.state !== "" || f.guard !== "";
  const act = (k: Known) =>
    k.session ? (
      <Btn kind="sm" icon="eye" onClick={() => go.run(k.session!.task ? `t:${k.session!.task}` : `s:${k.session!.id}`)}>{t("Watch")}</Btn>
    ) : needsYou(k) ? (
      <Btn kind="sm" icon="key" disabled={blocked} onClick={() => void task.run(() => signIn(k.a.alias))}>{k.state === "expired" ? t("Sign in again") : t("Sign in")}</Btn>
    ) : null;
  const states = STATE_FILTERS.map(([value, name]) => {
    const n = pick(all, { ...f, state: value }).length;
    return { value, name: <>{t(name)} {n}</>, disabled: !n && f.state !== value };
  });
  const brief = open !== undefined;
  return (
    <div className={`split ${brief ? "open" : ""}`}>
      <div className="col grow min0">
        <div className="top">
          <div>
            <h1 className="h1">{t("Accounts")} {many && <small>{all.length}</small>}</h1>
            {!many && <p className="m2">{t("Agents use these by name. They never see a password.")}</p>}
          </div>
          <span className="sp" />
          <Btn kind={brief ? "" : "pri"} icon="plus" onClick={add}>{small ? t("Add") : t("Add an account")}</Btn>
        </div>
        {!brief && <div className="inset"><Outcome of={task} /></div>}
        {many && (
          <div className="tools" role="search">
            <Search label={t("Name or site")} value={f.query} set={(query) => set({ query })} />
            {small || brief ? (
              <Pick label={t("State")} value={f.state} on={f.state !== ""} set={(v) => set({ state: v as StateFilter })}>
                {STATE_FILTERS.map(([v, name]) => <option key={v} value={v}>{v ? t(name) : t("Any state")}</option>)}
              </Pick>
            ) : (
              <Seg label={t("Show")} value={f.state} set={(state) => set({ state })} of={states} />
            )}
            {!brief && (
              <>
                <Pick label={t("What agents may do")} value={f.guard} on={f.guard !== ""} set={(v) => set({ guard: v as Guard | "" })}>
                  <option value="">{t("Agents may: any")}</option>
                  {ALL_GUARDS.map((g) => <option key={g} value={g}>{GUARDS[g].name}</option>)}
                </Pick>
                <span className="sp" />
                <Pick label={t("Order")} value={f.order} set={(v) => set({ order: v as AccountFilters["order"] })}>
                  <option value="name">{t("Sort: name")}</option>
                  <option value="used">{t("Sort: last used")}</option>
                </Pick>
              </>
            )}
          </div>
        )}
        {seen.length === 0 && (
          <div className="empty">
            <p>{t("No account fits.")}</p>
            <Btn onClick={() => set({ ...ALL_ACCOUNTS, order: f.order })}>{t("Show all {n}", { n: all.length })}</Btn>
          </div>
        )}
        {many ? (
          <div className={`table accounts ${brief ? "brief" : ""}`} ref={list} onKeyDown={arrows}>
            {seen.length > 0 && (
              <div className="th">
                <span>{t("Name and sites")}</span>{!brief && <span className="may">{t("Agents may")}</span>}<span>{t("State")}</span>
                {!brief && <><span className="used">{t("Last used")}</span><span /></>}
              </div>
            )}
            {seen.map((k) => (
              <div key={k.a.alias} className={open === k ? "td on" : "td"} aria-current={open === k}>
                <button type="button" data-row className="main0" aria-expanded={open === k} onClick={() => show(k)}>
                  <Disc of={siteOf(k.a)} />
                  <span className="tx"><b className="el" dir="auto"><Marked text={plain(k.a.alias)} words={found} /></b><small className="el"><Marked text={found.length ? listOf(k.a.sites) : sitesOf(k.a)} words={found} /></small></span>
                </button>
                {!brief && <span className="s may nw"><Bars of={k.a.guard} /> {GUARDS[k.a.guard].name}</span>}
                <span className="row"><State k={k} />{k.copies.length > 0 && !brief && <small className="s m2 nw">{count(k.copies.length, "copy", "copies")}</small>}</span>
                {!brief && <><span className="s m2 used">{used(k)}</span><span className="act">{act(k)}</span></>}
              </div>
            ))}
          </div>
        ) : (
          <div className="cards" ref={list} onKeyDown={arrows}>
            {seen.map((k) => (
              <div key={k.a.alias} className={open === k ? "plate card on" : "plate card"} aria-current={open === k}>
                <button type="button" data-row className="main0" aria-expanded={open === k} onClick={() => show(k)}>
                  <Disc of={siteOf(k.a)} />
                  <span className="tx">
                    <span className="row wrap"><b className="h3 el" dir="auto">{plain(k.a.alias)}</b><State k={k} /></span>
                    <span className="m2 el">{listOf(k.a.sites)}</span>
                    <small className="el" dir="auto">{latest(k)}</small>
                  </span>
                </button>
                {!brief && (
                  <>
                    <span className="may"><small className="s m2">{t("Agents may")}</small><b className="nw"><Bars of={k.a.guard} /> {GUARDS[k.a.guard].name}</b></span>
                    <span className="act">{act(k) ?? <Btn kind="sm" icon="play" onClick={() => go.use(k.a.alias)}>{t("Use in a task")}</Btn>}</span>
                  </>
                )}
              </div>
            ))}
          </div>
        )}
        {!many && !brief && (
          <p className="row m2 promise top0">
            <Icon name="shield" />
            <span>{t("Each account opens only on its own sites. If a page tries to lead an agent elsewhere with it, Airlock stops the step and writes it to the history.")}</span>
          </p>
        )}
      </div>
      {open && <Details key={open.a.alias} k={open} task={task} blocked={blocked} go={go} close={() => setView({ ...view, open: null })} />}
    </div>
  );
}

function latest(k: Known) {
  if (k.session) return t("{session} is using it", { session: plain(k.session.goal) || t("A session") });
  if (k.copies.length) return count(k.copies.length, "read-only copy open", "read-only copies open");
  const last = k.past[0];
  return last ? t("Last: {session}, {when}", { session: plain(last.goal) || t("a session without a goal"), when: since(last.at) }) : t("No agent has used it yet");
}

