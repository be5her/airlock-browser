import { t, type Text } from "./i18n";
import type { Tick } from "./lines";

const CLASS = { step: "st", asked: "ask", stopped: "no", steered: "yo", end: "end", now: "nowp" };
const NAMES: { [is in Tick["is"]]: Text } = { step: "a step", asked: "a question", stopped: "something was stopped", steered: "you steered", end: "the end", now: "now" };

/** The course of a session on one line. */
export function Course({ ticks, mini, at, pick }: {
  ticks: Tick[];
  mini?: boolean;
  /** Where the user is, from 0 to 100. */
  at?: number | null;
  /** Leads to a place on it. */
  pick?: (t: Tick) => void;
}) {
  const n = (is: Tick["is"]) => ticks.filter((tick) => tick.is === is).length;
  const says = t("Course: {asked} questions, {stopped} stopped, you steered {steered} times", { asked: n("asked"), stopped: n("stopped"), steered: n("steered") });
  return (
    <div className={mini ? "trk mini" : "trk"} role={pick ? "group" : "img"} aria-label={says}>
      {ticks.map((tick, i) => {
        const place = { left: `${tick.at}%`, ...(tick.wide ? { width: `${tick.wide}%` } : {}) };
        return pick ? (
          <button key={i} type="button" className="at" tabIndex={-1} style={{ left: `${tick.at}%` }} title={t(NAMES[tick.is])} aria-label={t(NAMES[tick.is])} onClick={() => pick(tick)}>
            <i className={CLASS[tick.is]} style={tick.wide ? { width: Math.max(14, tick.wide * 4) } : undefined} />
          </button>
        ) : (
          <i key={i} className={CLASS[tick.is]} style={place} />
        );
      })}
      {at != null && <i className="cur" style={{ left: `${at}%` }} />}
    </div>
  );
}
