import { useRef, useState } from "react";
import type { Pending } from "./api";
import type { Go } from "./go";
import { Icon } from "./icons";
import { headOf, kindOf } from "./kinds";
import { Question, Waited } from "./Question";
import { plain } from "./text";
import { arrows, Btn, useMedia } from "./ui";
import { count, t } from "./i18n";

/** Every question that waits, the oldest first. */
export function Questions({ all, open, go }: { all: Pending[]; open: (q: Pending) => void; go: Go }) {
  const [wish, setWish] = useState<number | null>(null);
  const small = useMedia("(max-width: 859px)");
  const place = useRef(0);
  if (!all.length)
    return (
      <div className="page center">
        <svg className="calm" viewBox="0 0 96 96" aria-hidden="true"><path d="M48 6l42 42-42 42L6 48z" /><path d="M33 49l11 11 20-24" /></svg>
        <h1 className="h2">{t("Nothing to answer")}</h1>
        <p className="m2">{t("When an agent wants to pay, delete, send or change something important, its question appears here and in a small window over your other apps.")}</p>
        <Btn icon="hist" onClick={() => go.history({ what: "asked" })}>{t("Look at earlier questions")}</Btn>
      </div>
    );
  const found = all.findIndex((q) => q.id === wish);
  // The next one moves up when one is answered.
  const at = found >= 0 ? found : Math.min(place.current, all.length - 1);
  place.current = at;
  const q = all[at]!;
  const turn = (to: number) => setWish(all[to]!.id);
  return (
    <div className="col fill">
      <div className="top line0">
        <h1 className="h1">{all.length === 1 ? t("A question waits for you") : count(all.length, "question waits for you", "questions wait for you")}</h1>
        <span className="sp" />
        {small && all.length > 1 ? (
          <span className="row turn">
            <Btn kind="sm qt" icon="back" label={t("Previous question")} disabled={at === 0} onClick={() => turn(at - 1)} />
            <b>{t("{n} of {all}", { n: at + 1, all: all.length })}</b>
            <Btn kind="sm qt" icon="fwd" label={t("Next question")} disabled={at === all.length - 1} onClick={() => turn(at + 1)} />
          </span>
        ) : all.length > 1 && <span className="s m2">{t("Oldest first")}</span>}
      </div>
      <div className="main">
        {!small && (
          <div className="qlist scroll" onKeyDown={arrows}>
            {all.map((x) => (
              <button key={x.id} type="button" data-row className={x === q ? "qli on" : "qli"} aria-current={x === q} onClick={() => setWish(x.id)}>
                <span className="ic-b ask"><Icon name={kindOf(x.kind).icon} /></span>
                <span className="tx">
                  <b>{headOf(x)}</b>
                  <small className="two-lines" dir="auto">{plain(x.goal)}</small>
                  <small><bdi>{x.account ? plain(x.account) : t("No account")}</bdi>{t(", ")}{x.waiting ? <>{t("waiting")} <Waited q={x} /></> : t("waits no more")}</small>
                </span>
              </button>
            ))}
            <p className="s m2">{t("The agents wait meanwhile. If one stops waiting, your answer still counts for a while.")}</p>
          </div>
        )}
        {/* Another question starts over, or a click could answer the wrong one. */}
        <Question key={q.id} q={q} form="list" open={() => open(q)} />
      </div>
    </div>
  );
}
