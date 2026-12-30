import { type ReactNode, useState } from "react";
import type { Halt, Provider } from "./api";
import { Icon, type IconName } from "./icons";
import { kindOf } from "./kinds";
import { TROUBLES } from "./runs";
import type { Item, Step } from "./lines";
import { count, lasted, plain, timeOf } from "./text";
import { Btn, Glass, Link, Tag } from "./ui";

const Time = ({ at }: { at: number }) => <time>{timeOf(at)}</time>;

/** What the user wrote, which nobody else can. */
export const Mine = ({ text, at, waits }: { text: string; at?: number; waits?: boolean }) => (
  <div className={waits ? "me waits" : "me"}>
    <div className="w">You{waits ? <time>not read yet</time> : at !== undefined && <Time at={at} />}</div>
    <div className="said" dir="auto">{plain(text)}</div>
  </div>
);

export const Agent = ({ text, at, writing }: { text: string; at?: number; writing?: boolean }) => (
  <div className="ag">
    <div className="w"><Icon name="agent" />Agent{at !== undefined && <Time at={at} />}</div>
    <div className="said" dir="auto">{plain(text)}{writing && <span className="caret blink" />}</div>
  </div>
);

const Did = ({ icon, title, end, kind = "", children }: {
  icon: IconName;
  title: ReactNode;
  end?: ReactNode;
  kind?: string;
  children?: ReactNode;
}) => (
  <div className={`did ${kind}`}>
    <div className="t"><Icon name={icon} /><span className="grow">{title}</span>{end}</div>
    {children}
  </div>
);

/** What became of a step. */
const signOf = (s: Step): IconName => (s.refused ? "bar" : s.failed ? "x" : s.open ? "agent" : "ok");

const Lines = ({ steps, now }: { steps: Step[]; now: boolean }) => (
  <ul>
    {steps.map((s, i) => {
      const last = now && i === steps.length - 1;
      return (
        <li key={i} className={last ? "now" : ""}>
          <Icon name={last && !s.failed && !s.refused ? "agent" : signOf(s)} />
          <span dir="auto">{plain(s.text)}{s.refused ? <i> not allowed</i> : s.failed && <i> did not work</i>}</span>
        </li>
      );
    })}
  </ul>
);

/** Steps in a row. They fold into one line when others follow. */
function Steps({ item, now }: { item: Extract<Item, { is: "did" }>; now: boolean }) {
  const [open, setOpen] = useState(false);
  const { steps, host } = item;
  const failed = steps.filter((s) => s.failed).length;
  const where = host && ` at ${plain(host)}`;
  if (now && steps.length > 1)
    return (
      <Did icon="agent" title={<>{count(steps.length, "step")}{where}</>} end={<time>now</time>}>
        {steps.length > 6 && !open && <ul><li><Link onClick={() => setOpen(true)}>{count(steps.length - 5, "earlier step")}</Link></li></ul>}
        <Lines steps={open || steps.length <= 6 ? steps : steps.slice(-5)} now />
      </Did>
    );
  if (steps.length === 1) {
    const [s] = steps as [Step];
    return (
      <Did icon={signOf(s)} title={<span className="two-lines" dir="auto">{plain(s.text)}</span>} end={now ? <time>now</time> : <Time at={item.at} />}>
        {s.failed && <p className="s m2">This did not work.</p>}
      </Did>
    );
  }
  return (
    <div className={open ? "did open" : "did"}>
      <button type="button" className="t" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon name="chev" />
        <span className="grow">{steps.length} steps{where}{failed > 0 && <small>, {failed} did not work</small>}</span>
        <Time at={item.at} />
      </button>
      {open && <Lines steps={steps} now={false} />}
    </div>
  );
}

function Asked({ item }: { item: Extract<Item, { is: "asked" }> }) {
  const at = plain(item.host);
  const end = <Time at={item.until} />;
  const message = item.message && <p className="s m2 said" dir="auto">“{plain(item.message)}”</p>;
  if (item.kind === "handoff") {
    const title = {
      open: "The agent needs your help",
      allowed: "You helped the agent",
      denied: "You did not want to do this",
      unanswered: "The agent needed your help, and no answer came",
    }[item.outcome];
    return <Did icon="help" kind={item.outcome === "denied" ? "no" : "ask"} title={title} end={end}>{message}</Did>;
  }
  const noun = kindOf(item.kind).noun;
  if (item.outcome === "denied") return <Did icon="bar" kind="no" title={`You did not allow ${noun} at ${at}`} end={end}>{message}</Did>;
  const title = {
    open: `Asks you about ${noun} at ${at}`,
    allowed: `You allowed ${noun} at ${at}`,
    unanswered: `No answer came about ${noun} at ${at}`,
  }[item.outcome];
  return (
    <Did icon="ask" kind="ask" title={title} end={end}>
      {item.lasting && <p className="s m2">Also for all others here, until the session ends.</p>}
      {message}
    </Did>
  );
}

const took = (from: number, until: number) => (until - from < 60_000 ? `${Math.max(1, Math.round((until - from) / 1000))} s` : lasted(until - from));

/** One entry of the conversation. */
export function Row({ item, now }: {
  item: Item;
  /** The agent is at it. */
  now: boolean;
}) {
  switch (item.is) {
    case "me":
      return <Mine text={item.text} at={item.at} />;
    case "agent":
      return <Agent text={item.text} at={item.at} />;
    case "did":
      return <Steps item={item} now={now} />;
    case "asked":
      return <Asked item={item} />;
    case "steered":
      return <Did icon="hand" kind="you" title={item.until ? `You steered for ${took(item.at, item.until)}` : "You took over"} end={<Time at={item.at} />} />;
    case "paused":
      return <Did icon="pause" kind="you" title={item.until ? `You paused the agent for ${took(item.at, item.until)}` : "You paused the agent"} end={<Time at={item.at} />} />;
    case "blocked":
      return (
        <Did icon="shield" kind="no" title={`Airlock stopped ${item.times > 1 ? `${item.times} requests` : "a request"}`} end={<Time at={item.at} />}>
          <p className="s m2 said">To {plain(item.host) || "a site"}: {plain(item.why)}</p>
        </Did>
      );
    case "signed-in":
      return item.error ? (
        <Did icon="key" kind="no" title="The stored login did not work" end={<Time at={item.at} />}><p className="s m2">{plain(item.error)}</p></Did>
      ) : (
        <Did icon="key" title="Signed in with the stored login" end={<Time at={item.at} />} />
      );
    case "closed":
      return <Did icon="stop" title={`The browser closed: ${plain(item.why)}`} end={<Time at={item.at} />} />;
    case "model":
      return <Did icon="chip" title={`Goes on with ${plain(item.name)}`} end={<Time at={item.at} />} />;
    case "reopened":
      return <Did icon="again" title="The browser was opened again" end={<Time at={item.at} />} />;
    case "shortened":
      return <Did icon="text" title="The AI got a summary of what was before this" end={<Time at={item.at} />} />;
    case "stopped":
      return <Did icon="warn" kind="no" title={haltTitle(item.halt)} end={<Time at={item.at} />} />;
    case "finished":
      return <Did icon="ok" title="Finished" end={<Time at={item.at} />} />;
  }
}

export function haltTitle(h: Halt): string {
  if (h.why === "provider") return `The AI stopped: ${TROUBLES[h.trouble.kind].short}`;
  return h.why === "browser" ? "The browser could not be opened" : "It has worked for a long time";
}

/** Why a task does not go on, and what the user can do about it. */
export function Stopped({ halt, provider, fallback, again, other, keys, busy }: {
  halt: Halt;
  /** The one that failed, unless it was removed. */
  provider: Provider | undefined;
  /** The name of the model to offer instead. */
  fallback: string | null;
  again: () => void;
  other: () => void;
  keys: (page: "billing" | "settings") => void;
  busy: boolean;
}) {
  const kind = halt.why === "provider" ? halt.trouble.kind : null;
  return (
    <div className="plate halt" role="alert">
      <div className="band no"><Icon name={halt.why === "long" ? "hist" : "warn"} /><b>{haltTitle(halt)}</b></div>
      <div className="col pad">
        {halt.why === "provider" && (
          <>
            <p>{plain(halt.name)} {TROUBLES[halt.trouble.kind].about} The page stays as it is.</p>
            {halt.trouble.said && (
              <Glass who={`${plain(halt.name)} answered`} icon="plug">
                <p className="mono s said">{halt.trouble.status !== null && `${halt.trouble.status}: `}{plain(halt.trouble.said)}</p>
              </Glass>
            )}
          </>
        )}
        {halt.why === "browser" && <p>{plain(halt.message)}</p>}
        {halt.why === "long" && <p>The agent has done very many steps without a word from you. Look at what it does, and let it go on if that is right.</p>}
        {fallback && <Btn kind="pri" icon="chip" disabled={busy} onClick={other}>Go on with {fallback}</Btn>}
        <div className="row wrap">
          <Btn kind={fallback ? "" : "pri"} icon="again" disabled={busy} onClick={again}>{halt.why === "long" ? "Let it go on" : "Try again"}</Btn>
          {kind === "no-credit" && provider?.maker && <Btn icon="ext" onClick={() => keys("billing")}>Add credit</Btn>}
          {kind === "key-refused" && <Btn icon="key" onClick={() => keys("settings")}>Enter a new key</Btn>}
        </div>
      </div>
    </div>
  );
}

export { Did, Tag };
