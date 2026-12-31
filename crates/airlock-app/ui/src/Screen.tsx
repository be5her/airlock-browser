import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { api, type Session } from "./api";
import { Icon } from "./icons";
import { keyInput, modifiers, type UserInput, within } from "./input";
import { Address } from "./Question";
import { hostOf, plain } from "./text";
import { Btn, Glass } from "./ui";
import { t } from "./i18n";

const BUTTONS = ["left", "middle", "right", "back", "forward"];

/** The page itself: a moving picture, and the keyboard and mouse of whoever steers. */
export function Screen({ id, steering, send, children }: {
  /** Without a session, the last picture stays. */
  id: string | null;
  steering: boolean;
  send: (i: UserInput) => void;
  /** Shown until there is a picture. */
  children: ReactNode;
}) {
  const img = useRef<HTMLImageElement>(null);
  const keys = useRef<HTMLTextAreaElement>(null);
  const [seen, setSeen] = useState(false);

  useEffect(() => {
    if (!id) return;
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
    // All other keys belong to the page, so there has to be one that leads out of it.
    if (e.key === "F6") {
      e.preventDefault();
      if (down) e.currentTarget.closest(".gk")?.querySelector<HTMLElement>(".pl .btn")?.focus();
      return;
    }
    const i = keyInput(e.nativeEvent, down);
    if (!i) return;
    e.preventDefault();
    send(i);
  };

  return (
    <div className={steering ? "screen steering" : "screen"}>
      {!seen && children}
      <img ref={img} alt={t("The page as the agent sees it")} draggable={false} hidden={!seen} />
      {steering && (
        <textarea
          ref={keys}
          className="keys"
          aria-label={t("Keyboard input for the page. F6 leads to the button that gives it back.")}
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

function AddressBar({ url, steering, go }: { url: string; steering: boolean; go: (url: string) => void }) {
  const [draft, setDraft] = useState<string | null>(null);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (draft?.trim()) go(/^[a-z]+:/i.test(draft.trim()) ? draft.trim() : `https://${draft.trim()}`);
    setDraft(null);
  };
  const safe = url.startsWith("https:");
  if (!steering)
    return <span className="ad" title={plain(url)}><Icon name={safe ? "lock" : "globe"} /><span dir="ltr"><Address url={url} /></span></span>;
  return (
    <form className="ad" onSubmit={submit}>
      <Icon name={safe ? "lock" : "globe"} />
      <input
        aria-label={t("Address")}
        dir="ltr"
        value={draft ?? plain(url)}
        spellCheck={false}
        onChange={(e) => setDraft(e.target.value)}
        onFocus={(e) => e.target.select()}
        onBlur={() => setDraft(null)}
      />
    </form>
  );
}

function PageDialog({ d, host, steering, send, steer }: {
  d: NonNullable<Session["dialog"]>;
  host: string;
  steering: boolean;
  send: (i: UserInput) => void;
  steer: () => void;
}) {
  const [kind, message, suggestion] = d;
  const [text, setText] = useState(suggestion);
  const answer = (accept: boolean) => send({ type: "dialog", accept, text: kind === "prompt" && accept ? text : null });
  return (
    <Glass who={t("{host} says", { host })}>
      <form
        className="col"
        onSubmit={(e) => {
          e.preventDefault();
          answer(true);
        }}
      >
        <p className="mono said" dir="auto">{plain(message)}</p>
        {kind === "prompt" && (
          <span className="in"><input aria-label={t("Answer")} value={text} disabled={!steering} onChange={(e) => setText(e.target.value)} /></span>
        )}
        {steering ? (
          <div className="row end">
            {kind !== "alert" && <Btn onClick={() => answer(false)}>{t("Cancel")}</Btn>}
            <Btn kind="you" type="submit">{t("OK")}</Btn>
          </div>
        ) : (
          <div className="row">
            <span className="s m2 grow">{t("The agent can answer this. To do it yourself, take over.")}</span>
            <Btn kind="sm" icon="hand" onClick={steer}>{t("Take over")}</Btn>
          </div>
        )}
      </form>
    </Glass>
  );
}

/** Who has the page: the agent, nobody while it waits for an answer, the user, or nobody at all. */
export type Hold = "agent" | "ask" | "you" | "off" | "err";

/** The frame round a page, which says who steers. */
export function Gasket({ hold, bar, tabs, url, steering = false, send, sheet, children }: {
  hold: Hold;
  bar: ReactNode;
  tabs: { id: number; name: string; active: boolean }[];
  url: string;
  steering?: boolean;
  send?: (i: UserInput) => void;
  /** Lies over the page. */
  sheet?: ReactNode;
  children: ReactNode;
}) {
  const go = (i: UserInput) => send?.(i);
  return (
    <div className={`gk ${hold}`}>
      <div className="pl">{bar}</div>
      <div className="gw">
        <div className="tabs" role="group" aria-label={t("Tabs")}>
          {tabs.map((tab) => (
            <span key={tab.id} className={tab.active ? "tab on" : "tab"}>
              <button type="button" disabled={!steering} aria-current={tab.active} onClick={() => go({ type: "switch-tab", tab: tab.id })}>{tab.name}</button>
              {steering && tabs.length > 1 && (
                <button type="button" className="shut" aria-label={t("Close {name}", { name: tab.name })} onClick={() => go({ type: "close-tab", tab: tab.id })}><Icon name="x" /></button>
              )}
            </span>
          ))}
        </div>
        <div className="ab">
          {steering && (
            <>
              <button type="button" className="nb" aria-label={t("Back")} onClick={() => go({ type: "back" })}><Icon name="back" /></button>
              <button type="button" className="nb" aria-label={t("Forward")} onClick={() => go({ type: "forward" })}><Icon name="fwd" /></button>
              <button type="button" className="nb" aria-label={t("Reload")} onClick={() => go({ type: "reload" })}><Icon name="rel" /></button>
            </>
          )}
          <AddressBar url={url} steering={steering} go={(u) => go({ type: "navigate", url: u })} />
        </div>
        <div className="pg">{children}</div>
        {sheet && <div className="sheet">{sheet}</div>}
      </div>
    </div>
  );
}

/** What the page itself wants from whoever steers. */
export function sheetOf(s: Session | null, send: (i: UserInput) => void, steer: () => void, choose: () => void): ReactNode {
  if (!s) return null;
  const host = plain(hostOf(s.tabs.find((t) => t.active)?.url ?? "")) || t("The page");
  if (s.dialog) return <PageDialog key={s.dialog.join()} d={s.dialog} host={host} steering={s.user} send={send} steer={steer} />;
  if (!s.wantsFile || !s.user) return null;
  return (
    <div className="plate pad col">
      <div className="qh">
        <span className="ic-b"><Icon name="up" /></span>
        <div>
          <h3 className="h3">{t("This page asks for a file")}</h3>
          <p className="m2">{t("{host} gets only what you choose now.", { host })}</p>
        </div>
      </div>
      <div className="row"><Btn kind="you" icon="file" onClick={choose}>{t("Choose a file…")}</Btn></div>
    </div>
  );
}
