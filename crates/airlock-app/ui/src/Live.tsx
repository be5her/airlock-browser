import { type FormEvent, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, type PastSession, type Pending, type Session } from "./api";
import type { Go } from "./go";
import { keyInput, modifiers, Sender, type UserInput, within } from "./input";
import { Question } from "./Question";
import { ago, hostOf, plain } from "./text";
import { Confirm } from "./ui";

const BUTTONS = ["left", "middle", "right", "back", "forward"];

/** The page itself: a moving picture, and the keyboard and mouse of whoever steers. */
function Screen({ id, steering, send }: { id: string; steering: boolean; send: (i: UserInput) => void }) {
  const img = useRef<HTMLImageElement>(null);
  const keys = useRef<HTMLTextAreaElement>(null);
  const [seen, setSeen] = useState(false);

  useEffect(() => {
    setSeen(false);
    let on = true;
    const stop = api.watch(id, (f) => {
      if (!on || !img.current) return;
      // Past React: this happens many times a second.
      img.current.src = `data:image/jpeg;base64,${f.data}`;
      setSeen(true);
    });
    return () => {
      on = false;
      stop();
    };
  }, [id]);

  useEffect(() => {
    if (steering) keys.current?.focus();
  }, [steering]);

  useEffect(() => {
    const el = img.current;
    if (!el || !steering) return;
    const mouse = (event: "mousePressed" | "mouseReleased" | "mouseMoved") => (e: PointerEvent) => {
      e.preventDefault();
      if (event === "mousePressed") {
        keys.current?.focus();
        el.setPointerCapture(e.pointerId);
      }
      const held = ["left", "right", "middle"].find((_, i) => e.buttons & (1 << i));
      send({
        type: "mouse",
        event,
        ...within(e, el.getBoundingClientRect()),
        button: event === "mouseMoved" ? (held ?? "none") : (BUTTONS[e.button] ?? "left"),
        buttons: e.buttons,
        clicks: event === "mouseMoved" ? 0 : clicks(e, event === "mousePressed"),
        modifiers: modifiers(e),
      });
    };
    // Pointer events do not count clicks.
    let last = { t: 0, x: 0, y: 0, b: -1, n: 1 };
    const clicks = (e: PointerEvent, down: boolean) => {
      if (down) {
        const again =
          e.timeStamp - last.t < 500 &&
          e.button === last.b &&
          Math.hypot(e.clientX - last.x, e.clientY - last.y) < 5;
        last = { t: e.timeStamp, x: e.clientX, y: e.clientY, b: e.button, n: again ? last.n + 1 : 1 };
      }
      return last.n;
    };
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      const unit = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? 600 : 1;
      send({ type: "wheel", ...within(e, el.getBoundingClientRect()), dx: e.deltaX * unit, dy: e.deltaY * unit });
    };
    const off = new AbortController();
    const o = { signal: off.signal };
    el.addEventListener("pointerdown", mouse("mousePressed"), o);
    el.addEventListener("pointerup", mouse("mouseReleased"), o);
    el.addEventListener("pointermove", mouse("mouseMoved"), o);
    el.addEventListener("wheel", wheel, { ...o, passive: false });
    el.addEventListener("contextmenu", (e) => e.preventDefault(), o);
    return () => off.abort();
  }, [steering, send]);

  const typed = (text: string) => {
    if (keys.current) keys.current.value = "";
    if (text) send({ type: "text", text });
  };
  const key = (down: boolean) => (e: React.KeyboardEvent) => {
    const i = keyInput(e.nativeEvent, down);
    if (!i) return;
    e.preventDefault();
    send(i);
  };

  return (
    <div className={steering ? "screen steering" : "screen"}>
      {!seen && <p className="empty">Waiting for the page…</p>}
      <img ref={img} alt="The page as the agent sees it" draggable={false} hidden={!seen} />
      {steering && (
        <textarea
          ref={keys}
          className="keys"
          aria-label="Keyboard input for the page"
          autoComplete="off"
          spellCheck={false}
          onKeyDown={key(true)}
          onKeyUp={key(false)}
          onPaste={(e) => {
            e.preventDefault();
            typed(e.clipboardData.getData("text/plain"));
          }}
          onCompositionEnd={(e) => typed(e.data)}
          // The emoji panel and voice typing press no keys.
          onInput={(e) => {
            if (!(e.nativeEvent as InputEvent).isComposing) typed(e.currentTarget.value);
          }}
        />
      )}
    </div>
  );
}

function Address({ url, steering, go }: { url: string; steering: boolean; go: (url: string) => void }) {
  const [draft, setDraft] = useState<string | null>(null);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (draft?.trim()) go(/^[a-z]+:/i.test(draft.trim()) ? draft.trim() : `https://${draft.trim()}`);
    setDraft(null);
  };
  return (
    <form className="address-bar" onSubmit={submit}>
      <input
        aria-label="Address"
        value={draft ?? plain(url)}
        readOnly={!steering}
        spellCheck={false}
        onChange={(e) => setDraft(e.target.value)}
        onFocus={(e) => steering && e.target.select()}
        onBlur={() => setDraft(null)}
      />
    </form>
  );
}

function Dialog({ d, steering, send }: { d: NonNullable<Session["dialog"]>; steering: boolean; send: (i: UserInput) => void }) {
  const [kind, message, suggestion] = d;
  const [text, setText] = useState(suggestion);
  const answer = (accept: boolean) =>
    send({ type: "dialog", accept, text: kind === "prompt" && accept ? text : null });
  return (
    <div className="page-dialog" role="group" aria-label="Dialog of the page">
      <h2>The page says</h2>
      <p dir="auto">{plain(message)}</p>
      {kind === "prompt" && (
        <input aria-label="Answer" value={text} disabled={!steering} onChange={(e) => setText(e.target.value)} />
      )}
      <div className="buttons">
        {kind !== "alert" && <button disabled={!steering} onClick={() => answer(false)}>Cancel</button>}
        <button disabled={!steering} onClick={() => answer(true)}>OK</button>
      </div>
    </div>
  );
}

/** A session, live. Give it the session's id as `key`. */
export function Live({ s, questions, refresh, go, record }: {
  s: Session;
  questions: Pending[];
  refresh: () => void;
  go: Go;
  /** What it did so far, unless no history is kept. */
  record: PastSession | undefined;
}) {
  const [error, setError] = useState<string | null>(null);
  const failed = useCallback((e: unknown) => setError(String(e)), []);
  const sender = useMemo(() => {
    const pass = async (i: UserInput) => {
      await api.input(s.id, i);
      // Tabs, dialogs and addresses show in the window itself.
      if (!["mouse", "wheel", "key", "text"].includes(i.type)) refresh();
    };
    return new Sender(pass, failed);
  }, [s.id, failed, refresh]);
  // What a click opens should not take a second to appear.
  useEffect(() => {
    if (!s.user) return;
    const t = setInterval(refresh, 250);
    return () => clearInterval(t);
  }, [s.user, refresh]);
  const send = useCallback(
    (i: UserInput) => {
      setError(null);
      sender.push(i);
    },
    [sender],
  );
  const run = (f: Promise<unknown>) => {
    setError(null);
    f.then(refresh, failed);
  };
  const active = s.tabs.find((t) => t.active);
  const steer = () => run(api.takeOver(s.id));

  return (
    <div className="live">
      <header>
        <div>
          <h1>
            {s.account ? <button className="link" onClick={() => go.account(s.account!)}>{plain(s.account)}</button> : "No account"}
            {s.copy && " (read-only copy)"}
          </h1>
          <p className="fine">
            {plain(s.goal) || "The agent gave no reason"} ·{" "}
            {s.user ? "you are steering" : s.busy ? "the agent is working" : `last used ${ago(s.idleSeconds)}`}
          </p>
        </div>
        {record && <button className="quiet" onClick={() => go.past(record)}>Steps so far</button>}
        <Confirm ask="End this session?" about="The agent loses the page. An account's login is saved." yes="End session" onYes={() => run(api.closeSession(s.id))}>End session</Confirm>
        {/* Answering a request for help gives the page back as well. */}
        {questions[0]?.kind === "handoff" && s.user ? null : s.user ? (
          <button className="primary" onClick={() => run(api.giveBack(s.id))}>Give back to the agent</button>
        ) : (
          <button className="primary" disabled={!active} onClick={steer}>Take over</button>
        )}
      </header>
      <nav className="tabs" aria-label="Tabs">
        {s.tabs.map((t) => (
          <span key={t.id} className={t.active ? "tab on" : "tab"}>
            <button disabled={!s.user} onClick={() => send({ type: "switch-tab", tab: t.id })}>
              {plain(hostOf(t.url)) || "New tab"}
            </button>
            {s.user && s.tabs.length > 1 && (
              <button aria-label="Close tab" onClick={() => send({ type: "close-tab", tab: t.id })}>×</button>
            )}
          </span>
        ))}
      </nav>
      <div className="bar">
        <button aria-label="Back" disabled={!s.user} onClick={() => send({ type: "back" })}>←</button>
        <button aria-label="Forward" disabled={!s.user} onClick={() => send({ type: "forward" })}>→</button>
        <button aria-label="Reload" disabled={!s.user} onClick={() => send({ type: "reload" })}>↻</button>
        <Address url={active?.url ?? ""} steering={s.user} go={(url) => send({ type: "navigate", url })} />
      </div>
      {error && <p className="error" role="alert">{error}</p>}
      {s.wantsFile && s.user && (
        <p className="notice">
          The page asks for a file.
          <button onClick={() => run(api.chooseFiles(s.id))}>Choose…</button>
        </p>
      )}
      {s.dialog && <Dialog key={s.dialog.join()} d={s.dialog} steering={s.user} send={send} />}
      <div className="stage">
        <Screen id={s.id} steering={s.user} send={send} />
        {questions[0] && (
          <aside>
            {s.user && questions[0].kind !== "handoff" && (
              <p className="notice">Allowing this gives the page back to the agent.</p>
            )}
            {questions.length > 1 && <p className="count">1 of {questions.length} questions</p>}
            <Question key={questions[0].id} q={questions[0]} onOpen={s.user ? undefined : steer} />
          </aside>
        )}
      </div>
    </div>
  );
}
