import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, type Choice, type PastSession, type Pending, type Providers, type Session as Live, type Status } from "./api";
import { Course } from "./Course";
import type { Go } from "./go";
import { Icon } from "./icons";
import { Sender, type UserInput } from "./input";
import { allowedInWords, headOf, kindOf } from "./kinds";
import { type Answering, Answers, Arm, QuestionBody, useAnswer } from "./Question";
import type { Run } from "./runs";
import { Agent, Mine, Row, Stopped } from "./Record";
import { course, items, sum } from "./lines";
import { type Moment, momentAt, moments, pageAt } from "./moments";
import { Gasket, type Hold, Screen, sheetOf } from "./Screen";
import { hostOf, lasted, plain, timeOf } from "./text";
import { Shot, ThenPage } from "./Then";
import { type Asking, Band, Bars, Btn, Dialog, GUARDS, Item, Link, type MenuItem, More, Seg, useAsking, useMedia, useTask } from "./ui";
import { type Talk, useEntries, useTalk } from "./useTalk";

interface Props {
  run: Run;
  providers: Providers | null;
  /** Its latest record, unless no history is kept. */
  record: PastSession | undefined;
  refresh: () => void;
  go: Go;
}

/** Money, as far as it is worth telling. */
export const usd = (n: number) => (n < 0.01 ? "less than $0.01" : `about $${n.toFixed(2)}`);

const SMALL = "(max-width: 859px), (max-height: 599px)";

/** The page as it was at a time of the past, while the session goes on. */
function LookBack({ record, at, back, ended }: { record: PastSession; at: number; back: () => void; ended: boolean }) {
  const [all, setAll] = useState<Moment[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let on = true;
    api.pastSession(record.name).then((r) => on && setAll(moments(r.entries)), (e) => on && setError(String(e)));
    return () => {
      on = false;
    };
    // Again for a later moment, which may be newer than what was read.
  }, [record.name, at]);
  if (error || !all) return <p className="empty">{error ?? "Looking it up…"}</p>;
  return <ThenPage name={record.name} all={all} n={momentAt(all, at)} end={<Btn kind="sm" icon="fwd" onClick={back}>{ended ? "Back" : "Back to live"}</Btn>} />;
}

/** The last picture that the record has, for a page that is closed. */
function LastPicture({ record }: { record: PastSession | undefined }) {
  const [shot, setShot] = useState<{ entry: number; spot: null } | null>(null);
  const name = record?.name;
  useEffect(() => {
    if (!name) return;
    let on = true;
    api.pastSession(name).then((r) => {
      const all = moments(r.entries);
      const n = all.findLastIndex((_, i) => pageAt(all, i).picture);
      if (on && n >= 0) setShot({ entry: pageAt(all, n).picture!.entry, spot: null });
    }, () => {});
    return () => {
      on = false;
    };
  }, [name]);
  if (!name || !shot) return <p className="empty">The page is closed.</p>;
  return <Shot name={name} entry={shot.entry} spot={null} alt="The last picture of the page" />;
}

/** The end of a task in numbers. */
function Plate({ talk, provider, history }: { talk: Talk; provider: string; history?: () => void }) {
  const { status, lines } = talk;
  const s = useMemo(() => sum(lines), [lines]);
  const { account, copy } = status.order;
  const done = status.state.is === "finished";
  return (
    <div className="plate sum">
      <div className="row head">
        <Icon name={done ? "ok" : "stop"} />
        <b className="grow">{done ? "Finished" : `Ended: ${plain((status.state as { why?: string }).why ?? "")}`}</b>
        <span className="s">{lasted(s.time)}, {s.steps} {s.steps === 1 ? "step" : "steps"}</span>
      </div>
      <dl className="kv">
        {s.allowed.length > 0 && <><dt>You allowed</dt><dd><b>{allowedInWords(s.allowed)}</b></dd></>}
        {s.refused > 0 && <><dt>You refused</dt><dd><b>{s.refused}</b></dd></>}
        {s.sites.length > 0 && <><dt>Sites</dt><dd>{s.sites.map(plain).join(", ")}</dd></>}
        <dt>Account</dt><dd>{account ? `${plain(account)}${copy ? ", read-only copy" : ", login saved"}` : "None"}</dd>
        <dt>AI cost</dt><dd>{status.cost === null ? "not known" : usd(status.cost)} at {plain(provider)}</dd>
      </dl>
      {history && <div className="row s foot"><Icon name="hist" /><Link onClick={history}>See every step in the history</Link></div>}
    </div>
  );
}

function ModelDialog({ providers, now, choose, close }: { providers: Providers; now: Choice; choose: (c: Choice) => void; close: () => void }) {
  return (
    <Dialog close={close}>
      <h2 className="h2">Another AI model</h2>
      <p className="m2">It takes over with the next answer, and gets the whole conversation to read.</p>
      <div className="list">
        {providers.list.flatMap((p) =>
          p.models.map((m) => {
            const on = now.provider === p.id && now.model === m.id;
            return (
              <Item
                key={`${p.id} ${m.id}`}
                icon={<Icon name="chip" />}
                name={plain(m.name)}
                about={`${plain(p.name)} gets your text and what the pages show`}
                on={on}
                end={on && <Icon name="ok" />}
                onClick={() => {
                  close();
                  if (!on) choose({ provider: p.id, model: m.id });
                }}
              />
            );
          }),
        )}
      </div>
      <div className="row end"><Btn onClick={close}>Cancel</Btn></div>
    </Dialog>
  );
}

/** The box for messages, and the buttons. The box stays the same one while a question comes
 *  and goes, so nothing that is being typed gets lost. */
function Foot({ run, q, by, text, setText, status, send, pause, giveBack, openPage, busy, small }: {
  run: Run;
  q: Pending | undefined;
  by: Answering;
  text: string;
  setText: (t: string) => void;
  /** Of a task. Agents from outside get no messages. */
  status: Status | null;
  send: () => void;
  pause: (on: boolean) => void;
  giveBack: () => void;
  openPage: () => void;
  busy: boolean;
  small: boolean;
}) {
  const steering = run.session?.user ?? false;
  const written = text.trim() !== "";
  const buttons = q && <Answers q={q} by={by} steering={steering} open={openPage} wide={small} />;
  if (!status) {
    const name = plain(run.session?.agent ?? "") || "The agent";
    if (q)
      return (
        <>
          <Arm on={by.armed} />
          <footer className="qf">
            {buttons}
            <p className="row s m2 top0"><Icon name="plug" /><span>{name} gives the orders here. For another instruction, write to it there.</span></p>
          </footer>
        </>
      );
    const paused = run.session?.paused ?? false;
    return (
      <footer className="comp outside">
        <div className="row top0">
          <Icon name="plug" />
          <div className="grow">
            <b>{name} gives the orders here.</b>
            <p className="s m2">
              {paused
                ? "Paused by you. It waits with its next step."
                : "Talk to it in its own window. In Airlock you see what it does, answer its questions and can take over."}
            </p>
          </div>
          {!steering && <Btn kind={paused ? "sm you" : "sm"} icon={paused ? "play" : "pause"} onClick={() => pause(!paused)}>{paused ? "Let it go on" : "Pause"}</Btn>}
        </div>
      </footer>
    );
  }
  const over = !status.live;
  const stopped = status.state.is === "stopped";
  const no = q?.kind === "handoff" ? "I won't do this" : "Don't allow";
  const refuses = q && !steering;
  const hint = refuses ? (
    written ? <><b>Sending means “{no}”.</b> The agent does this instead.</> : <>Sending a message means “{no}” for this step.</>
  ) : steering ? "The agent reads this note when you give the page back."
    : over ? "Opens the browser again where you left it."
    : stopped ? "Sending this also tries again."
    : status.paused ? "Paused. It answers, but does nothing on the page."
    : status.state.is === "idle" ? "The page stays open meanwhile."
    : "It reads this after the current step.";
  const asks = refuses ? "Or tell the agent what to do instead"
    : steering ? "A note for the agent"
    : over ? `Ask for something else${run.account ? ", with the same account" : ""}`
    : status.state.is === "idle" ? "Answer the agent"
    : "Write to the agent";
  const ready = written && !busy && (!refuses || by.ready);
  const sender = (
    <Btn
      key="send"
      kind={`${refuses ? "" : "sm "}${ready ? (refuses || steering ? "you" : "pri") : "off"}`}
      icon="send"
      disabled={!ready}
      onClick={send}
    >
      {over ? "Continue" : steering ? "Send note" : "Send"}
    </Btn>
  );
  return (
    <>
      {q && <Arm key="arm" on={by.armed} />}
      <footer key="foot" className={q ? "qf" : "comp"}>
        <div key="line" className="ln">
          <textarea
            className="box"
            dir="auto"
            rows={q ? 1 : 2}
            aria-label="Message to the agent"
            placeholder={asks}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
              e.preventDefault();
              // It never presses one of the other buttons.
              if (ready) send();
            }}
          />
          {q && sender}
        </div>
        {q ? (
          <>
            <p className={written ? "hint has" : "hint"}>{hint}</p>
            {buttons}
          </>
        ) : (
          <div key="row" className="row">
            <span className="hint grow">{hint}</span>
            {steering ? (
              <Btn kind="you sm" icon="agent" disabled={busy} onClick={giveBack}>{written ? "Give back with note" : "Give back"}</Btn>
            ) : (
              <>
                {status.live && !stopped && status.state.is === "working" && (
                  <Btn kind={status.paused ? "sm you" : "sm"} icon={status.paused ? "play" : "pause"} onClick={() => pause(!status.paused)}>
                    {status.paused ? "Let it go on" : "Pause"}
                  </Btn>
                )}
                {sender}
              </>
            )}
          </div>
        )}
      </footer>
    </>
  );
}

function holdOf(run: Run, status: Status | null, asks: boolean): Hold {
  const s = run.session;
  if (!s) return status?.state.is === "stopped" ? "err" : "off";
  if (s.user) return "you";
  if (asks) return "ask";
  if (status?.state.is === "stopped") return "err";
  if (s.paused || status?.paused) return "off";
  // It has said something and waits, so nobody uses the page.
  return status?.state.is === "idle" ? "off" : "agent";
}

/** A session with its live page: of a task, or of an agent from outside. */
function View({ run, providers, record, refresh, go, talk, trouble }: Props & {
  talk: Talk | null;
  /** Why the conversation cannot be shown. */
  trouble?: string | null;
}) {
  const status = talk?.status ?? run.task;
  const session = run.session;
  const outside = useEntries(run.task ? null : (session?.id ?? null), 900);
  const lines = talk?.lines ?? outside;
  const all = useMemo(() => items(lines), [lines]);
  const q = run.questions[0];
  const by = useAnswer(q?.id ?? null);
  const small = useMedia(SMALL);
  const [tab, setTab] = useState<"talk" | "page">("talk");
  const [text, setText] = useState("");
  const [look, setLook] = useState<number | null>(null);
  const [models, setModels] = useState(false);
  const [asking, ask] = useAsking();
  const task = useTask(refresh);
  const { run: attempt } = task;
  const failed = useCallback((e: unknown) => void attempt(() => Promise.reject(e)), [attempt]);
  const steering = session?.user ?? false;
  const id = status?.id ?? null;
  // What the page was when it closed.
  const last = useRef<Live | null>(session);
  if (session) last.current = session;
  const shown = session ?? last.current;

  // A question is about the page.
  const asks = q?.id;
  useEffect(() => {
    if (asks !== undefined || steering) {
      setTab("page");
      setLook(null);
    }
  }, [asks, steering]);

  const sender = useMemo(() => {
    const pass = async (i: UserInput) => {
      if (!session) return;
      await api.input(session.id, i);
      // Tabs, dialogs and addresses show in the window itself.
      if (!["mouse", "wheel", "key", "text"].includes(i.type)) refresh();
    };
    return new Sender(pass, failed);
  }, [session?.id, failed, refresh]);
  const input = useCallback((i: UserInput) => sender.push(i), [sender]);
  // What a click opens should not take a second to appear.
  useEffect(() => {
    if (!steering) return;
    const t = setInterval(refresh, 250);
    return () => clearInterval(t);
  }, [steering, refresh]);

  const steer = () => {
    setLook(null);
    setTab("page");
    void attempt(() => api.takeOver(session!.id));
  };
  const tell = async () => {
    const said = text;
    await api.tellTask(id!, said);
    // Unless the user went on typing.
    setText((now) => (now === said ? "" : now));
  };
  const send = () => {
    if (q && !steering) by.instead(tell);
    else void attempt(tell);
  };
  const giveBack = () => {
    const note = async () => {
      if (id && text.trim()) await tell();
    };
    // An answer to a request for help gives the page back as well.
    if (q?.kind === "handoff")
      return by.instead(async () => {
        await note();
        await api.answer(q.id, "allow-once");
      });
    void attempt(async () => {
      await note();
      await api.giveBack(session!.id);
    });
  };
  const pause = (on: boolean) => void attempt(async () => (id ? api.pauseTask(id, on) : api.pauseSession(session!.id, on)));

  const choice = status?.order.model;
  const provider = providers?.list.find((p) => p.id === choice?.provider);
  const stopped = status?.state.is === "stopped" ? status.state.halt : null;
  const other = providers?.fallback ?? null;
  const fallback =
    stopped?.why === "provider" && other && (other.provider !== choice?.provider || other.model !== choice?.model)
      ? providers?.list.find((p) => p.id === other.provider)?.models.find((m) => m.id === other.model)
      : undefined;
  const live = status ? status.live : session !== null;
  const guard = session?.guard ?? status?.order.guard ?? null;
  const agent = plain(session?.agent ?? shown?.agent ?? "") || "An agent";
  const company = provider ? plain(provider.name) : "the AI provider";

  const history = record ? () => go.past(record) : undefined;
  const ends: Asking = {
    title: "End this session?",
    about: (
      <>
        <p>The agent stops now and its browser closes. What it has done on the sites stays as it is.</p>
        <p className="row s m2 top0">
          <Icon name={run.account ? "key" : "text"} />
          <span>
            {run.account && !run.copy && <>The login of <b>{plain(run.account)}</b> is saved. </>}
            {status ? "You can continue the conversation later." : "The agent is told that you ended it."}
          </span>
        </p>
      </>
    ),
    yes: "End session",
    icon: "stop",
    no: "Keep working",
    onYes: () => void attempt(() => (id ? api.endTask(id) : api.closeSession(session!.id))),
  };
  const more: MenuItem[] = [
    ...(status && live ? [{ icon: "again" as const, name: "Use this task again", run: () => go.again(status) }] : []),
    ...(status && providers ? [{ icon: "chip" as const, name: "Choose another AI model…", about: `Now ${plain(status.model)}`, run: () => setModels(true) }] : []),
    ...(!status && session && !steering
      ? [{ icon: session.paused ? ("play" as const) : ("pause" as const), name: session.paused ? "Let it go on" : "Pause the agent", run: () => pause(!session.paused) }]
      : []),
    ...(history ? [{ icon: "hist" as const, name: "Every step, in the history", run: history }] : []),
    ...(run.account ? [{ icon: "key" as const, name: `About ${plain(run.account)}`, run: () => go.account(run.account!) }] : []),
    ...(status && !live
      ? [{
          icon: "del" as const, name: "Delete this conversation…", danger: true,
          run: () => ask({
            title: "Delete this conversation?",
            about: <p>What you and the agent wrote is deleted for good. The records of its sessions stay in the history.</p>,
            yes: "Delete it", icon: "del", no: "Keep it",
            onYes: () => void attempt(async () => {
              await api.removeTask(id!);
              go.to("start");
            }),
          }),
        }]
      : []),
  ];

  const head = (
    <header className="shead">
      <div className="g">
        <h1 className="h3" dir="auto" title={run.name}>{run.name}</h1>
        <div className="row s m2 meta">
          {status ? null : <span className="mi0"><Icon name="plug" /><span><b>{agent}</b>, from outside</span></span>}
          {run.account && (
            <span className="mi0"><Icon name="key" /><Link onClick={() => go.account(run.account!)}>{plain(run.account)}</Link>{run.copy && <span className="nw">(read-only copy)</span>}</span>
          )}
          {!run.account && <span className="mi0"><Icon name="globe" />No account</span>}
          {!small && guard && <span className="mi0"><Bars of={guard} />{GUARDS[guard].name}</span>}
          {!small && status && <span className="mi0"><Icon name="chip" />{plain(status.model)}</span>}
          {!small && status?.cost != null && live && <span className="mi0">{usd(status.cost)}</span>}
        </div>
      </div>
      <span className="sp" />
      {small && (
        <Seg label="What to show" value={tab} set={setTab} of={[{ value: "talk", name: status ? "Talk" : "Steps" }, { value: "page", name: "Page" }]} />
      )}
      {live ? (
        <Btn kind="sm dano" icon="stop" onClick={() => ask(ends)}>End</Btn>
      ) : status ? (
        <Btn kind="sm" icon="again" onClick={() => go.again(status)}>Use again</Btn>
      ) : (
        history && <Btn kind="sm" icon="hist" onClick={history}>Open in history</Btn>
      )}
      {more.length > 0 && <More items={more} />}
    </header>
  );

  const until = lines.at(-1)?.at;
  const hold = holdOf(run, status, q !== undefined);
  const take = session && <Btn kind="sm" icon="hand" disabled={!session.tabs.length} onClick={steer}>Take over</Btn>;
  const bar: Record<Hold, ReactNode> = {
    agent: <><Icon name="agent" /><span>The agent is steering</span><small>live</small><span className="sp" />{take}</>,
    ask: <><Icon name="ask" /><span>The agent waits for {q?.kind === "handoff" ? "your help" : "your answer"}</span><span className="sp" />{take}</>,
    you: (
      <>
        <Icon name="hand" full /><span>You are steering</span><small title="Your keys go to the page. F6 leads out of it.">The agent waits.</small><span className="sp" />
        <Btn kind="inv" icon="agent" disabled={q?.kind === "handoff" && !by.ready} onClick={giveBack}>
          {text.trim() ? "Give back with note" : q?.kind === "handoff" ? "Done, give back" : "Give back"}
        </Btn>
      </>
    ),
    err: <><Icon name="pause" /><span>Nobody is steering</span><small>{session ? "The page stays open." : "The page is closed."}</small><span className="sp" />{take}</>,
    off: !session ? (
      live ? <><Icon name="agent" /><span>The browser opens</span></>
      : <><Icon name="stop" /><span>Session ended{until !== undefined && ` ${timeOf(until)}`}</span><small>last picture</small></>
    ) : status?.state.is === "idle" && !status.paused ? (
      <><Icon name="agent" /><span>The agent wrote to you</span><small>Nobody is steering.</small><span className="sp" />{take}</>
    ) : (
      <><Icon name="pause" /><span>Paused by you</span><small>Nobody is steering.</small><span className="sp" />{take}</>
    ),
  };

  const url = shown?.tabs.find((t) => t.active)?.url ?? "";
  const ticks = useMemo(() => course(lines, !live), [lines, live]);
  const pickTick = record
    ? (t: { line?: number; is: string }) => (t.line === undefined ? setLook(null) : setLook(lines[t.line]?.at ?? null))
    : undefined;
  const page = (
    <section className="live" aria-label="The page">
      {look !== null && record ? (
        <LookBack record={record} at={look} ended={!live} back={() => setLook(null)} />
      ) : (
        <Gasket
          hold={hold}
          bar={bar[hold]}
          url={url}
          steering={steering}
          send={input}
          tabs={(shown?.tabs ?? []).map((t) => ({ id: t.id, name: plain(hostOf(t.url)) || "New tab", active: t.active }))}
          sheet={sheetOf(session, input, steer, () => void attempt(() => api.chooseFiles(session!.id)))}
        >
          <Screen id={session?.id ?? null} steering={steering} send={input}>
            {live || session ? <p className="empty">Waiting for the page…</p> : <LastPicture record={record} />}
          </Screen>
        </Gasket>
      )}
      {!small && (
        <div className="tr0">
          <span className="nw">{lines[0] ? timeOf(lines[0].at) : ""}</span>
          <Course ticks={ticks} pick={pickTick} />
          <span className="nw">{live ? "live" : until !== undefined && timeOf(until)}</span>
        </div>
      )}
    </section>
  );

  const working = live && !steering && !q && !(status?.paused ?? session?.paused) && (!status || status.state.is === "working");
  const list = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const grown = `${lines.length} ${talk?.draft.length} ${status?.waiting.length} ${status?.state.is} ${asks} ${tab} ${status?.retry?.at} ${live} ${!!history} ${task.error}`;
  useEffect(() => {
    const el = list.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [grown]);
  // The question takes some of its room.
  useEffect(() => {
    const el = list.current;
    if (!el) return;
    const o = new ResizeObserver(() => stick.current && (el.scrollTop = el.scrollHeight));
    o.observe(el);
    return () => o.disconnect();
  }, [small, tab]);

  const phase = status && working && !talk?.draft && {
    quiet: null, opening: "Opens the browser", thinking: "Thinks", acting: null, shortening: "Sums up what was before, to keep it short enough",
  }[status.phase];
  const foot = (
    <Foot
      run={run} q={q} by={by} text={text} setText={setText} status={status} send={send} pause={pause} giveBack={giveBack}
      openPage={steer} busy={task.busy} small={small}
    />
  );
  const talkPane = (
    <section className="rec" aria-label={status ? "Conversation" : "Steps"}>
      <div
        className="sc"
        ref={list}
        tabIndex={0}
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
        }}
      >
        {!status && <p className="s m2">Steps, as Airlock recorded them</p>}
        {trouble && <Band kind="no" icon="warn" alert>{trouble}</Band>}
        {all.map((item, i) => {
          // The plates below say it better.
          if (i === all.length - 1 && (item.is === "stopped" || item.is === "finished")) return null;
          return <Row key={item.key} item={item} now={working && item.is === "did" && i === all.length - 1} />;
        })}
        {talk?.draft && <Agent text={talk.draft} writing />}
        {phase && <p className="phase s m2"><i className="blink" />{phase}</p>}
        {status?.retry && live && (
          <Band kind="warn" icon="hist" actions={<Btn kind="sm" onClick={() => void attempt(() => api.goOnTask(id!, null))}>Try now</Btn>}>
            <b>{company} does not answer.</b> Trying again at {timeOf(status.retry.at, true)}.
          </Band>
        )}
        {status?.waiting.map((w, i) => <Mine key={i} text={w} waits />)}
        {stopped && (
          <Stopped
            halt={stopped}
            provider={provider}
            fallback={fallback ? plain(fallback.name) : null}
            busy={task.busy}
            again={() => void attempt(() => api.goOnTask(id!, null))}
            other={() => void attempt(() => api.goOnTask(id!, other))}
            keys={(p) => (p === "billing" ? void attempt(() => api.openProviderPage(provider!.wire, "billing")) : go.settings("ai"))}
          />
        )}
        {talk && !live && (status?.state.is === "finished" || status?.state.is === "ended") && (
          <Plate talk={talk} provider={company} history={history} />
        )}
        {!status && !live && (
          <div className="plate pad col">
            <h3 className="h3">This session has ended</h3>
            <p className="m2">{history ? "The full record is in the history." : "There is no record of it, since the history is turned off."}</p>
            {history && <div><Btn kind="pri" icon="hist" onClick={history}>See what happened</Btn></div>}
          </div>
        )}
        {task.error && <Band kind="no" icon="warn" alert>{task.error}</Band>}
      </div>
      {q && (
        <div className="qs">
          {run.questions.length > 1 && <p className="s b">1 of {run.questions.length} questions</p>}
          <QuestionBody key={q.id} q={q} form="side" />
        </div>
      )}
      {(status || live) && foot}
    </section>
  );

  return (
    <div className={`session ${small ? "small" : ""}`}>
      {!(small && steering) && head}
      <div className="main">
        {(!small || tab === "talk") && talkPane}
        {(!small || tab === "page") && (
          <div className="col grow min0">
            {page}
            {small && q && !steering && (
              <div className="qs brief">
                <div className="row">
                  <span className="ic-b ask"><Icon name={kindOf(q.kind).icon} /></span>
                  <div className="grow">
                    <b>{headOf(q)}</b>
                    <div className="s m2 el">{plain(q.action)} “<bdi>{plain(q.page.label)}</bdi>”. <Link onClick={() => setTab("talk")}>All details</Link></div>
                  </div>
                </div>
              </div>
            )}
            {small && (q || steering) && !(steering && !status) && foot}
            {small && task.error && <Band kind="no" icon="warn" alert>{task.error}</Band>}
          </div>
        )}
      </div>
      {models && providers && choice && (
        <ModelDialog providers={providers} now={choice} close={() => setModels(false)} choose={(c) => void attempt(() => api.setTaskModel(id!, c))} />
      )}
      {asking}
    </div>
  );
}

function OfTask(p: Props) {
  const { talk, error, refresh } = useTalk(p.run.task!.id);
  const both = useCallback(() => {
    refresh();
    p.refresh();
  }, [refresh, p.refresh]);
  return <View {...p} refresh={both} talk={talk} trouble={error} />;
}

/** Give it the key of the run as `key`. */
export const Session = (p: Props) => (p.run.task ? <OfTask {...p} /> : <View {...p} talk={null} />);
