import type { Tick } from "./lines";

const CLASS = { step: "st", asked: "ask", stopped: "no", steered: "yo", end: "end", now: "nowp" };
const NAMES = { step: "a step", asked: "a question", stopped: "something was stopped", steered: "you steered", end: "the end", now: "now" };

/** The course of a session on one line. */
export function Course({ ticks, mini, at, pick }: {
  ticks: Tick[];
  mini?: boolean;
  /** Where the user is, from 0 to 100. */
  at?: number | null;
  /** Leads to a place on it. */
  pick?: (t: Tick) => void;
}) {
  const n = (is: Tick["is"]) => ticks.filter((t) => t.is === is).length;
  const says = `Course: ${n("asked")} questions, ${n("stopped")} stopped, you steered ${n("steered")} times`;
  return (
    <div className={mini ? "trk mini" : "trk"} role={pick ? "group" : "img"} aria-label={says}>
      {ticks.map((t, i) => {
        const place = { left: `${t.at}%`, ...(t.wide ? { width: `${t.wide}%` } : {}) };
        return pick ? (
          <button key={i} type="button" className="at" tabIndex={-1} style={{ left: `${t.at}%` }} title={NAMES[t.is]} aria-label={NAMES[t.is]} onClick={() => pick(t)}>
            <i className={CLASS[t.is]} style={t.wide ? { width: Math.max(14, t.wide * 4) } : undefined} />
          </button>
        ) : (
          <i key={i} className={CLASS[t.is]} style={place} />
        );
      })}
      {at != null && <i className="cur" style={{ left: `${at}%` }} />}
    </div>
  );
}
