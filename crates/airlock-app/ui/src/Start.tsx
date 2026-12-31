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
import { hostOf, plain, size } from "./text";
import { ALL_GUARDS, arrows, Band, Bars, Btn, GUARDS, Item, Link, Outcome, Popup, Tag, useMedia, useTask } from "./ui";
import { useEntries } from "./useTalk";
import { allOf, count, listOf, rich, t, type Text } from "./i18n";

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
  a.saved === null ? <Tag kind="out" icon="key">{t("Not signed in yet")}</Tag> : <Tag kind="pl" icon="ok">{t("Signed in")}</Tag>;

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
        <span className="in search"><Icon name="find" /><input type="search" aria-label={t("Name or site")} placeholder={t("Name or site")} value={find} onChange={(e) => setFind(e.target.value)} /></span>
      )}
      <div className="scroll">
        {list.map((a) => (
          <Item
            key={a.alias}
            icon={<Disc of={siteOf(a)} />}
            name={plain(a.alias)}
            about={hint?.account === a && draft.account !== a.alias ? t("Suggested, because you wrote “{word}”", { word: hint.word }) : listOf(a.sites)}
            end={signedIn(a)}
            on={draft.account === a.alias && !draft.copy}
            onClick={() => choose(a.alias)}
          />
        ))}
        {list.length === 0 && accounts.length > 0 && <p className="empty">{t("No account fits.")}</p>}
      </div>
      {accounts.length > 0 && <div className="hr" />}
      <Item icon={<Icon name="globe" />} name={t("No account")} about={t("Browse like a stranger, signed in nowhere")} on={draft.account === null} onClick={() => choose(null)} />
      {now && now.saved !== null && (
        <Item
          icon={<Icon name="eye" />}
          name={t("Read-only copy of {name}", { name: plain(now.alias) })}
          about={t("Signed in, but can change nothing. Several at once are possible.")}
          on={draft.account === now.alias && draft.copy}
          onClick={() => choose(now.alias, true)}
        />
      )}
      <Item icon={<Icon name="plus" />} name={t("Add an account")} onClick={go.addAccount} />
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
        <span>{t("Address to begin at")}</span>
        <span className="in mono"><input value={url} dir="ltr" spellCheck={false} placeholder="example.com/orders" onChange={(e) => setUrl(e.target.value)} /></span>
        <small>{ok ? t("Without one, the agent finds the way itself.") : t("This is not a web address.")}</small>
      </label>
      <div className="row">
        <Btn kind={ok ? "pri sm" : "off sm"} type="submit" disabled={!ok}>{t("Use it")}</Btn>
        {draft.url && <Btn kind="sm" onClick={() => { set({ url: "" }); close(); }}>{t("Let the agent decide")}</Btn>}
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
          dir={draft.text ? "auto" : undefined}
          rows={2}
          aria-label={t("What should be done?")}
          placeholder={o.accounts.length ? t("Write what should be done. Type @ to name an account.") : t("Write what should be done.")}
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
          <div className="menu names" id="names" role="listbox" aria-label={t("Accounts")}>
            {names.map((a, i) => (
              <button key={a.alias} type="button" role="option" aria-selected={i === at} className={i === at ? "mi on" : "mi"} onPointerDown={(e) => { e.preventDefault(); name(a); }}>
                <Disc of={siteOf(a)} />
                <span className="grow"><b>{plain(a.alias)}</b><small>{listOf(a.sites)}</small></span>
              </button>
            ))}
          </div>
        )}
        {draft.files.length > 0 && (
          <div className="row wrap files">
            {draft.files.map((f) => (
              <span key={f.path} className="tag" title={f.path}>
                <Icon name="file" /><bdi>{f.name}</bdi>{f.size > 0 && <small>{size(f.size)}</small>}
                <button type="button" aria-label={t("Leave out {name}", { name: f.name })} onClick={() => set({ files: draft.files.filter((x) => x !== f) })}><Icon name="x" /></button>
              </span>
            ))}
          </div>
        )}
        <div className="choices">
          <Choice name={t("Account")} label={t("Account")} className="accounts" value={draft.account ? listOf([plain(draft.account), draft.copy && t("read-only")]) : t("No account")}>
            {(close) => <Accounts accounts={o.accounts} draft={draft} set={set} hint={hint} close={close} go={go} />}
          </Choice>
          <Choice name={t("The agent may")} label={t("What the agent may do")} value={<><Bars of={draft.copy ? "read-only" : guard} />{GUARDS[draft.copy ? "read-only" : guard].short}</>}>
            {(close) =>
              ALL_GUARDS.map((g) => (
                <Item
                  key={g}
                  icon={<Bars of={g} />}
                  name={GUARDS[g].name}
                  about={guards.includes(g) ? GUARDS[g].about : t("{name} is set to “{rule}”, and that counts here as well.", { name: plain(chosen!.alias), rule: GUARDS[chosen!.guard].name })}
                  on={(draft.copy ? "read-only" : guard) === g}
                  disabled={!guards.includes(g) || (draft.copy && g !== "read-only")}
                  onClick={() => { set({ guard: g }); close(); }}
                />
              ))}
          </Choice>
          <Choice name={t("AI model")} label={t("AI model")} value={model ? plain(model.name) : t("None")}>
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
                <Item icon={<Icon name="set" />} name={t("AI providers and models")} onClick={() => go.settings("ai")} />
              </>
            )}
          </Choice>
          <Choice name={t("Start page")} label={t("Start page")} className="right" value={draft.url ? plain(hostOf(address(draft.url) ?? draft.url)) : t("Agent decides")}>
            {(close) => <StartPage draft={draft} set={set} close={close} />}
          </Choice>
          <div className="row do">
            <Btn icon="clip" label={t("Attach files")} disabled={task.busy} onClick={attach} />
            <Btn kind={ready ? "pri" : "off"} icon="play" disabled={!ready} onClick={start}>{t("Start")}</Btn>
          </div>
        </div>
      </div>
      <Outcome of={task} />
      {hint && (
        <Band icon="key" actions={<Btn kind="sm" onClick={() => set({ account: hint.account.alias, copy: false })}>{t("Use it")}</Btn>}>
          {rich("<b>Use {name}?</b> You wrote “{word}”. Without an account, the agent is signed in nowhere.", { name: plain(hint.account.alias), word: hint.word })}
        </Band>
      )}
      {draft.text.trim() ? (
        <section className="gets">
          <h2 className="h3">{t("What this session gets")}</h2>
          <dl className="kv">
            <dt>{t("Signed in at")}</dt><dd>{chosen ? (chosen.saved === null ? t("{sites}, nowhere else. You have not signed in to it yet", { sites: allOf(chosen.sites) }) : t("{sites}, nowhere else", { sites: allOf(chosen.sites) })) : t("no site")}</dd>
            <dt>{t("Asks you")}</dt><dd>{asksFor(draft, guard, chosen !== undefined)}</dd>
            {draft.files.length > 0 && <><dt>{t("May upload")}</dt><dd>{t("{files} that you attached, after asking you", { files: count(draft.files.length, "file") })}</dd></>}
            <dt>{t("Never sees")}</dt><dd>{t("your passwords, cookies or the API key")}</dd>
            {model && <><dt>{t("Sends to")}</dt><dd>{chosen
              ? rich("<b>{name}</b>: your text and what the pages show, also from your account", { name: plain(model.provider) })
              : rich("<b>{name}</b>: your text and what the pages show", { name: plain(model.provider) })}</dd></>}
          </dl>
        </section>
      ) : model && (
        <p className="s m2">{t("Your text and what the pages show go to {provider}, which runs {model}.", { provider: plain(model.provider), model: plain(model.name) })}</p>
      )}
    </>
  );
}

function asksFor(d: Draft, guard: Draft["guard"], account: boolean) {
  if (d.copy || guard === "read-only") return t("nothing, since it cannot change anything");
  if (guard === "every-change") return t("before every change");
  return account
    ? t("before it pays, deletes, sends, uploads or changes security settings")
    : t("before it uploads, or pays on a page with card fields. Elsewhere it is a stranger and can go on by itself");
}

/** A running session, with its course as far as it is known. */
function Running({ r, open }: { r: Run; open: () => void }) {
  const lines = useEntries(r.session?.id ?? null, 4000);
  const ticks = useMemo(() => course(lines, r.state === "end"), [lines, r.state]);
  const q = r.questions[0];
  const agent = !r.task && (plain(r.session?.agent ?? "") || t("From outside"));
  const about = [agent, r.account ? plain(r.account) : !agent && t("No account"), r.account !== null && r.copy && t("read-only copy")];
  const what = q ? t("wants {what}", { what: t(kindOf(q.kind).noun) }) : r.says;
  return (
    <div className="run">
      <Porthole of={r.site} state={r.state} />
      <div className="grow">
        <div className="b el" dir="auto">{r.name}</div>
        <div className="s m2 el">{listOf([...about, what])}</div>
      </div>
      <Course ticks={ticks} mini />
      <Btn kind="sm" data-row onClick={open}>{q ? t("Answer") : r.task && !r.task.live ? t("Read") : r.state === "idle" && r.task ? t("Reply") : t("Watch")}</Btn>
    </div>
  );
}

const FIRST: [Text, Text, Text, IconName][] = [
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
        <h2 className="h2">{t("No AI is connected yet")}</h2>
        <p className="m2">{t("To give tasks here, Airlock needs an AI that does the thinking. You pay the provider directly for what you use.")}</p>
        <div className="row"><Btn kind="pri" icon="chip" onClick={() => go.settings("ai")}>{t("Connect an AI")}</Btn></div>
      </div>
      <div className="col">
        <h2 className="h2">{t("You already use an agent?")}</h2>
        <p className="m2">
          {t("Claude Code and other MCP clients work without a key.")}
          {names.length > 0 && ` ${names.length > 1 ? t("{names} are connected.", { names: allOf(names) }) : t("{names} is connected.", { names: names[0]! })}`}
          {names.length > 0 && mine.length > 0 && ` ${t("Open now: {sessions}.", { sessions: count(mine.length, "session") })}`}
        </p>
        <div className="row wrap">
          {mine[0] && <Btn icon="eye" onClick={() => go.run(mine[0]!.key)}>{t("Watch its session")}</Btn>}
          <Btn kind={mine[0] ? "qt" : ""} icon="plug" onClick={() => go.settings("outside")}>{names.length ? t("Connect another") : t("Connect it")}</Btn>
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
        <Band kind="ask" icon={kindOf(asks.kind).icon} actions={<Btn kind="sm" onClick={() => go.to("questions")}>{t("Answer")}</Btn>}>
          <b>{headOf(asks)}</b> <span className="s">{rich("{agent} has waited {time}.", { agent: (!asks.task && plain(asks.agent ?? "")) || t("The agent"), time: <Waited q={asks} /> })}</span>
        </Band>
      )}
      <div>
        <h1 className="h1">{t("What should be done?")}</h1>
        {fresh && <p className="m2 lead">{t("Write it as you would to a colleague. You can watch, step in, and stop at any time.")}</p>}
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
          <h2 className="h3">{t("Good first tasks. None of them needs an account.")}</h2>
          <div className="three">
            {FIRST.map(([name, text, about, icon]) => (
              <button key={name} type="button" className="plate pad col idea" onClick={() => set({ text: t(text) })}>
                <span className="row b"><Icon name={icon} />{t(name)}</span>
                <span>{t(text)}</span>
                <span className="sp" />
                <small className="s m2">{t(about)}</small>
              </button>
            ))}
          </div>
        </section>
      )}
      {!none && o.accounts.length === 0 && !draft.text && (
        <Band icon="key" actions={<Btn icon="plus" onClick={go.addAccount}>{t("Add an account")}</Btn>}>
          {rich("<b>Want it to work where you are signed in?</b> Add an account. The agent uses it by name and never sees the password.")}
        </Band>
      )}
      {fresh && !draft.text && <p className="row s m2"><Icon name="ask" />{t("In your accounts you are asked before it pays, deletes or sends anything, and before every upload.")}</p>}
      {(runs.length > 0 || before.length > 0) && (
        <div className={before.length && runs.length ? "halves" : ""}>
          {runs.length > 0 && (
            <section>
              <h2 className="h3">{t("Running now")} <small>{runs.length}</small></h2>
              <div className="plate rows" onKeyDown={arrows}>{runs.map((r) => <Running key={r.key} r={r} open={() => go.run(r.key)} />)}</div>
            </section>
          )}
          {before.length > 0 && (
            <section>
              <div className="row"><h2 className="h3 grow">{t("Do it again")}</h2><Link onClick={() => go.history({ from: "here" })}>{t("All conversations")}</Link></div>
              <div className="plate rows" onKeyDown={arrows}>
                {before.map(({ head, times }) => (
                  <button key={head.id} type="button" data-row className="run again" title={plain(head.order.text)} onClick={() => go.again(head)}>
                    <Icon name="again" />
                    <span className="grow">
                      <b dir="auto">{plain(head.name)}</b>
                      <small className="s m2">{listOf([head.order.account ? plain(head.order.account) : t("No account"), (head.order.copy || head.order.guard === "read-only") && t("only look")])}</small>
                    </span>
                    {times > 1 && <small className="s m2 nw">{count(times, "time")}</small>}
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
