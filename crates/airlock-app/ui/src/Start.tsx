import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { type Account, api, type Head, type Overview, type Providers } from "./api";
import { Course } from "./Course";
import type { Go } from "./go";
import { Disc, Icon, type IconName, Porthole } from "./icons";
import { headOf, kindOf } from "./kinds";
import { Waited } from "./Question";
import type { Run } from "./runs";
import { course } from "./lines";
import { address, again, type Draft, EMPTY, matching, mention, modelOf, orderOf, siteOf, suggest } from "./draft";
import { count, hostOf, plain, size } from "./text";
import { ALL_GUARDS, arrows, Band, Bars, Btn, GUARDS, Item, Link, Outcome, Popup, Tag, useMedia, useTask } from "./ui";
import { useEntries } from "./useTalk";

/** One of the choices below the text. */
function Choice({ name, label, value, children, className }: {
  name: string;
  label: string;
  value: ReactNode;
  children: (close: () => void) => ReactNode;
  className?: string;
}) {
  return (
    <Popup label={label} className={className} button={(p) => (
      <button type="button" className={`choice ${p["aria-expanded"] ? "on" : ""}`} {...p}>
        <small>{name}</small>
        <span><b>{value}</b><Icon name="chev" /></span>
      </button>
    )}>
      {children}
    </Popup>
  );
}

const signedIn = (a: Account) =>
  a.saved === null ? <Tag kind="out" icon="key">Not signed in yet</Tag> : <Tag kind="pl" icon="ok">Signed in</Tag>;

function Accounts({ accounts, draft, set, hint, close, go }: {
  accounts: Account[];
  draft: Draft;
  set: (d: Partial<Draft>) => void;
  hint: ReturnType<typeof suggest>;
  close: () => void;
  go: Go;
}) {
  const [find, setFind] = useState("");
  const list = matching(accounts, find.trim());
  // The one that was named comes first.
  if (hint && !find) list.sort((a, b) => Number(b === hint.account) - Number(a === hint.account));
  const choose = (account: string | null, copy = false) => {
    set({ account, copy });
    close();
  };
  const now = accounts.find((a) => a.alias === draft.account) ?? hint?.account ?? null;
  return (
    <>
      {accounts.length > 5 && (
        <span className="in search"><Icon name="find" /><input type="search" aria-label="Name or site" placeholder="Name or site" value={find} onChange={(e) => setFind(e.target.value)} /></span>
      )}
      <div className="scroll">
        {list.map((a) => (
          <Item
            key={a.alias}
            icon={<Disc of={siteOf(a)} />}
            name={plain(a.alias)}
            about={hint?.account === a && draft.account !== a.alias ? `Suggested, because you wrote “${hint.word}”` : a.sites.join(", ")}
            end={signedIn(a)}
            on={draft.account === a.alias && !draft.copy}
            onClick={() => choose(a.alias)}
          />
        ))}
        {list.length === 0 && accounts.length > 0 && <p className="empty">No account fits.</p>}
      </div>
      {accounts.length > 0 && <div className="hr" />}
      <Item icon={<Icon name="globe" />} name="No account" about="Browse like a stranger, signed in nowhere" on={draft.account === null} onClick={() => choose(null)} />
      {now && now.saved !== null && (
        <Item
          icon={<Icon name="eye" />}
          name={`Read-only copy of ${plain(now.alias)}`}
          about="Signed in, but can change nothing. Several at once are possible."
          on={draft.account === now.alias && draft.copy}
          onClick={() => choose(now.alias, true)}
        />
      )}
      <Item icon={<Icon name="plus" />} name="Add an account" onClick={go.addAccount} />
    </>
  );
}

function StartPage({ draft, set, close }: { draft: Draft; set: (d: Partial<Draft>) => void; close: () => void }) {
  const [url, setUrl] = useState(draft.url);
  const ok = !url.trim() || address(url) !== null;
  return (
    <form
      className="col pad"
      onSubmit={(e) => {
        e.preventDefault();
        if (!ok) return;
        set({ url: url.trim() });
        close();
      }}
    >
      <label className={ok ? "fld" : "fld bad"}>
        <span>Address to begin at</span>
        <span className="in mono"><input value={url} dir="ltr" spellCheck={false} placeholder="example.com/orders" onChange={(e) => setUrl(e.target.value)} /></span>
        <small>{ok ? "Without one, the agent finds the way itself." : "This is not a web address."}</small>
      </label>
      <div className="row">
        <Btn kind={ok ? "pri sm" : "off sm"} type="submit" disabled={!ok}>Use it</Btn>
        {draft.url && <Btn kind="sm" onClick={() => { set({ url: "" }); close(); }}>Let the agent decide</Btn>}
      </div>
    </form>
  );
}

/** Where a task is written and gets what it needs. */
function Compose({ o, providers, draft, set, go, started }: {
  o: Overview;
  providers: Providers;
  draft: Draft;
  set: (d: Partial<Draft>) => void;
  go: Go;
  started: (id: string) => void;
}) {
  const task = useTask();
  const box = useRef<HTMLTextAreaElement>(null);
  const [cursor, setCursor] = useState(0);
  const [at, setAt] = useState(0);
  const [shut, setShut] = useState<string | null>(null);
  const model = modelOf(providers, draft.model);
  const hint = draft.account === null ? suggest(draft.text, o.accounts) : null;
  const typed = mention(draft.text, cursor);
  const names = typed && shut !== typed.word ? matching(o.accounts, typed.word).slice(0, 6) : [];
  const chosen = o.accounts.find((a) => a.alias === draft.account);
  const guards = chosen ? ALL_GUARDS.slice(0, GUARDS[chosen.guard].bars) : ALL_GUARDS;
  // The account's own rule counts if it is stricter.
  const guard = guards.includes(draft.guard) ? draft.guard : guards.at(-1)!;
  const badUrl = draft.url.trim() !== "" && address(draft.url) === null;
  const ready = draft.text.trim() !== "" && model !== null && !task.busy && !badUrl;
  useEffect(() => box.current?.focus(), []);
  // It grows with the text.
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = "0";
    el.style.height = `${el.scrollHeight}px`;
  }, [draft.text]);

  const start = () => {
    if (!ready) return;
    void task.run(async () => {
      started(await api.startTask(orderOf({ ...draft, guard }, model.choice)));
    });
  };
  const name = (a: Account) => {
    if (!typed) return;
    const text = `${draft.text.slice(0, typed.from)}${a.alias} ${draft.text.slice(cursor)}`;
    set({ text, account: a.alias, copy: false });
    const to = typed.from + a.alias.length + 1;
    requestAnimationFrame(() => {
      box.current?.focus();
      box.current?.setSelectionRange(to, to);
      setCursor(to);
    });
  };
  const attach = () =>
    void task.run(async () => {
      const files = await api.attachFiles();
      const had = new Set(draft.files.map((f) => f.path));
      set({ files: [...draft.files, ...files.filter((f) => !had.has(f.path))] });
    });
  return (
    <>
      <div className="write">
        <textarea
          ref={box}
          dir="auto"
          rows={2}
          aria-label="What should be done?"
          placeholder={o.accounts.length ? "Write what should be done. Type @ to name an account." : "Write what should be done."}
          value={draft.text}
          aria-expanded={names.length > 0}
          aria-controls="names"
          onChange={(e) => {
            set({ text: e.target.value });
            setCursor(e.target.selectionStart);
            setAt(0);
            setShut(null);
          }}
          onSelect={(e) => setCursor(e.currentTarget.selectionStart)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;
            if (names.length) {
              const by = { ArrowDown: 1, ArrowUp: -1 }[e.key];
              if (by) setAt((at + by + names.length) % names.length);
              else if (e.key === "Enter" || e.key === "Tab") name(names[at] ?? names[0]!);
              else if (e.key === "Escape") setShut(typed!.word);
              else return;
              return e.preventDefault();
            }
            if (e.key !== "Enter" || e.shiftKey) return;
            e.preventDefault();
            start();
          }}
        />
        {names.length > 0 && (
          <div className="menu names" id="names" role="listbox" aria-label="Accounts">
            {names.map((a, i) => (
              <button key={a.alias} type="button" role="option" aria-selected={i === at} className={i === at ? "mi on" : "mi"} onPointerDown={(e) => { e.preventDefault(); name(a); }}>
                <Disc of={siteOf(a)} />
                <span className="grow"><b>{plain(a.alias)}</b><small>{a.sites.join(", ")}</small></span>
              </button>
            ))}
          </div>
        )}
        {draft.files.length > 0 && (
          <div className="row wrap files">
            {draft.files.map((f) => (
              <span key={f.path} className="tag" title={f.path}>
                <Icon name="file" /><bdi>{f.name}</bdi>{f.size > 0 && <small>{size(f.size)}</small>}
                <button type="button" aria-label={`Leave out ${f.name}`} onClick={() => set({ files: draft.files.filter((x) => x !== f) })}><Icon name="x" /></button>
              </span>
            ))}
          </div>
        )}
        <div className="choices">
          <Choice name="Account" label="Account" className="accounts" value={draft.account ? `${plain(draft.account)}${draft.copy ? ", read-only" : ""}` : "No account"}>
            {(close) => <Accounts accounts={o.accounts} draft={draft} set={set} hint={hint} close={close} go={go} />}
          </Choice>
          <Choice name="The agent may" label="What the agent may do" value={<><Bars of={draft.copy ? "read-only" : guard} />{GUARDS[draft.copy ? "read-only" : guard].short}</>}>
            {(close) =>
              ALL_GUARDS.map((g) => (
                <Item
                  key={g}
                  icon={<Bars of={g} />}
                  name={GUARDS[g].name}
                  about={guards.includes(g) ? GUARDS[g].about : `${plain(chosen!.alias)} is set to “${GUARDS[chosen!.guard].name}”, and that counts here as well.`}
                  on={(draft.copy ? "read-only" : guard) === g}
                  disabled={!guards.includes(g) || (draft.copy && g !== "read-only")}
                  onClick={() => { set({ guard: g }); close(); }}
                />
              ))}
          </Choice>
          <Choice name="AI model" label="AI model" value={model ? plain(model.name) : "None"}>
            {(close) => (
              <>
                <div className="scroll">
                  {providers.list.flatMap((p) =>
                    p.models.map((m) => (
                      <Item
                        key={`${p.id} ${m.id}`}
                        icon={<Icon name="chip" />}
                        name={plain(m.name)}
                        about={plain(p.name)}
                        on={model?.choice.provider === p.id && model.choice.model === m.id}
                        onClick={() => { set({ model: { provider: p.id, model: m.id } }); close(); }}
                      />
                    )),
                  )}
                </div>
                <div className="hr" />
                <Item icon={<Icon name="set" />} name="AI providers and models" onClick={() => go.settings("ai")} />
              </>
            )}
          </Choice>
          <Choice name="Start page" label="Start page" className="right" value={draft.url ? plain(hostOf(address(draft.url) ?? draft.url)) : "Agent decides"}>
            {(close) => <StartPage draft={draft} set={set} close={close} />}
          </Choice>
          <div className="row do">
            <Btn icon="clip" label="Attach files" disabled={task.busy} onClick={attach} />
            <Btn kind={ready ? "pri" : "off"} icon="play" disabled={!ready} onClick={start}>Start</Btn>
          </div>
        </div>
      </div>
      <Outcome of={task} />
      {hint && (
        <Band icon="key" actions={<Btn kind="sm" onClick={() => set({ account: hint.account.alias, copy: false })}>Use it</Btn>}>
          <b>Use {plain(hint.account.alias)}?</b> You wrote “{hint.word}”. Without an account, the agent is signed in nowhere.
        </Band>
      )}
      {draft.text.trim() ? (
        <section className="gets">
          <h2 className="h3">What this session gets</h2>
          <dl className="kv">
            <dt>Signed in at</dt><dd>{chosen ? `${chosen.sites.join(" and ")}, nowhere else${chosen.saved === null ? ". You have not signed in to it yet" : ""}` : "no site"}</dd>
            <dt>Asks you</dt><dd>{asksFor(draft, guard, chosen !== undefined)}</dd>
            {draft.files.length > 0 && <><dt>May upload</dt><dd>{count(draft.files.length, "file")} that you attached, after asking you</dd></>}
            <dt>Never sees</dt><dd>your passwords, cookies or the API key</dd>
            {model && <><dt>Sends to</dt><dd><b>{plain(model.provider)}</b>: your text and what the pages show{chosen ? ", also from your account" : ""}</dd></>}
          </dl>
        </section>
      ) : model && (
        <p className="s m2">Your text and what the pages show go to {plain(model.provider)}, which runs {plain(model.name)}.</p>
      )}
    </>
  );
}

function asksFor(d: Draft, guard: Draft["guard"], account: boolean) {
  if (d.copy || guard === "read-only") return "nothing, since it cannot change anything";
  if (guard === "every-change") return "before every change";
  return account
    ? "before it pays, deletes, sends, uploads or changes security settings"
    : "before it uploads, or pays on a page with card fields. Elsewhere it is a stranger and can go on by itself";
}

/** A running session, with its course as far as it is known. */
function Running({ r, open }: { r: Run; open: () => void }) {
  const lines = useEntries(r.session?.id ?? null, 4000);
  const ticks = useMemo(() => course(lines, r.state === "end"), [lines, r.state]);
  const q = r.questions[0];
  const agent = !r.task && (plain(r.session?.agent ?? "") || "From outside");
  const about = [agent, r.account ? plain(r.account) + (r.copy ? ", read-only copy" : "") : !agent && "No account"].filter(Boolean).join(", ");
  const what = q ? `wants ${kindOf(q.kind).noun}` : r.says;
  return (
    <div className="run">
      <Porthole of={r.site} state={r.state} />
      <div className="grow">
        <div className="b el" dir="auto">{r.name}</div>
        <div className="s m2 el">{about}, {what}</div>
      </div>
      <Course ticks={ticks} mini />
      <Btn kind="sm" data-row onClick={open}>{q ? "Answer" : r.task && !r.task.live ? "Read" : r.state === "idle" && r.task ? "Reply" : "Watch"}</Btn>
    </div>
  );
}

const FIRST: [string, string, string, IconName][] = [
  ["Compare", "Find three quotes for 40 stackable chairs, delivered to my town, and put them in a table.", "Reads several shops", "find"],
  ["Find out", "Is the city museum open on the next public holiday, and what does a family ticket cost?", "One or two pages", "globe"],
  ["Read for me", "Read the terms of this phone contract and tell me how I get out of it.", "Give it a start page", "text"],
];

function NoAI({ o, runs, go }: { o: Overview; runs: Run[]; go: Go }) {
  const mine = runs.filter((r) => !r.task);
  const names = [...new Set(o.clients.map((c) => plain(c.name)))];
  return (
    <div className="noai">
      <div className="col">
        <h2 className="h2">No AI is connected yet</h2>
        <p className="m2">To give tasks here, Airlock needs an AI that does the thinking. You pay the provider directly for what you use.</p>
        <div className="row"><Btn kind="pri" icon="chip" onClick={() => go.settings("ai")}>Connect an AI</Btn></div>
      </div>
      <div className="col">
        <h2 className="h2">You already use an agent?</h2>
        <p className="m2">
          Claude Code and other MCP clients work without a key.
          {names.length > 0 && ` ${names.join(" and ")} ${names.length > 1 ? "are" : "is"} connected${mine.length ? ` and has ${count(mine.length, "session")} open` : ""}.`}
        </p>
        <div className="row wrap">
          {mine[0] && <Btn icon="eye" onClick={() => go.run(mine[0]!.key)}>Watch its session</Btn>}
          <Btn kind={mine[0] ? "qt" : ""} icon="plug" onClick={() => go.settings("outside")}>{names.length ? "Connect another" : "Connect it"}</Btn>
        </div>
      </div>
    </div>
  );
}

export function Start({ o, runs, providers, heads, draft, setDraft, go }: {
  o: Overview;
  runs: Run[];
  providers: Providers | null;
  /** Earlier conversations. */
  heads: Head[];
  draft: Draft;
  setDraft: (d: Draft) => void;
  go: Go;
}) {
  const small = useMedia("(max-height: 599px)");
  const before = useMemo(() => again(heads.filter((h) => h.state.is !== "working")).slice(0, small ? 3 : 6), [heads, small]);
  const asks = runs.flatMap((r) => r.questions).sort((a, b) => a.asked - b.asked)[0];
  const set = (some: Partial<Draft>) => setDraft({ ...draft, ...some });
  const none = providers !== null && !providers.list.some((p) => p.models.length);
  const fresh = !none && heads.length === 0 && runs.length === 0;
  return (
    <div className={`page start ${fresh ? "fresh" : ""}`}>
      {asks && (
        <Band kind="ask" icon={kindOf(asks.kind).icon} actions={<Btn kind="sm" onClick={() => go.to("questions")}>Answer</Btn>}>
          <b>{headOf(asks)}</b> <span className="s">{asks.task ? "The agent" : plain(asks.agent ?? "") || "The agent"} has waited <Waited q={asks} />.</span>
        </Band>
      )}
      <div>
        <h1 className="h1">What should be done?</h1>
        {fresh && <p className="m2 lead">Write it as you would to a colleague. You can watch, step in, and stop at any time.</p>}
      </div>
      {none ? <NoAI o={o} runs={runs} go={go} /> : providers && (
        <Compose
          o={o}
          providers={providers}
          draft={draft}
          set={set}
          go={go}
          started={(id) => {
            // The choices are often the same the next time.
            setDraft({ ...EMPTY, guard: draft.guard, model: draft.model });
            go.run(`t:${id}`);
          }}
        />
      )}
      {fresh && !draft.text && (
        <section>
          <h2 className="h3">Good first tasks. None of them needs an account.</h2>
          <div className="three">
            {FIRST.map(([name, text, about, icon]) => (
              <button key={name} type="button" className="plate pad col idea" onClick={() => set({ text })}>
                <span className="row b"><Icon name={icon} />{name}</span>
                <span>{text}</span>
                <span className="sp" />
                <small className="s m2">{about}</small>
              </button>
            ))}
          </div>
        </section>
      )}
      {!none && o.accounts.length === 0 && !draft.text && (
        <Band icon="key" actions={<Btn icon="plus" onClick={go.addAccount}>Add an account</Btn>}>
          <b>Want it to work where you are signed in?</b> Add an account. The agent uses it by name and never sees the password.
        </Band>
      )}
      {fresh && !draft.text && <p className="row s m2"><Icon name="ask" />In your accounts you are asked before it pays, deletes or sends anything, and before every upload.</p>}
      {(runs.length > 0 || before.length > 0) && (
        <div className={before.length && runs.length ? "halves" : ""}>
          {runs.length > 0 && (
            <section>
              <h2 className="h3">Running now <small>{runs.length}</small></h2>
              <div className="plate rows" onKeyDown={arrows}>{runs.map((r) => <Running key={r.key} r={r} open={() => go.run(r.key)} />)}</div>
            </section>
          )}
          {before.length > 0 && (
            <section>
              <div className="row"><h2 className="h3 grow">Do it again</h2><Link onClick={() => go.history({ from: "here" })}>All conversations</Link></div>
              <div className="plate rows" onKeyDown={arrows}>
                {before.map(({ head, times }) => (
                  <button key={head.id} type="button" data-row className="run again" title={plain(head.order.text)} onClick={() => go.again(head)}>
                    <Icon name="again" />
                    <span className="grow">
                      <b dir="auto">{plain(head.name)}</b>
                      <small className="s m2">{head.order.account ? plain(head.order.account) : "No account"}{(head.order.copy || head.order.guard === "read-only") && ", only look"}</small>
                    </span>
                    {times > 1 && <small className="s m2 nw">{times} times</small>}
                  </button>
                ))}
              </div>
            </section>
          )}
        </div>
      )}
    </div>
  );
}
