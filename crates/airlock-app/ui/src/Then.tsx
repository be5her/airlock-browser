import { type ReactNode, useEffect, useState } from "react";
import { api } from "./api";
import { Icon } from "./icons";
import { type Moment, pageAt } from "./moments";
import { Gasket } from "./Screen";
import { hostOf, plain, timeOf } from "./text";
import { Marked, Seg } from "./ui";

/** A picture from a record. */
export function Shot({ name, entry, spot, alt }: { name: string; entry: number; spot: [number, number] | null; alt: string }) {
  const [data, setData] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let on = true;
    setData(null);
    setFailed(false);
    api.pastPicture(name, entry).then((d) => on && (d ? setData(d) : setFailed(true)), () => on && setFailed(true));
    return () => {
      on = false;
    };
  }, [name, entry]);
  if (failed) return <p className="empty">The picture cannot be read.</p>;
  if (!data) return <p className="empty">Loading the picture…</p>;
  return (
    <div className="shot">
      <img src={`data:image/jpeg;base64,${data}`} alt={alt} />
      {spot && <i className="spot" style={{ left: `${spot[0] * 100}%`, top: `${spot[1] * 100}%` }} />}
    </div>
  );
}

/** The page as it was at a moment: its picture, or the text that the agent got. */
export function ThenPage({ name, all, n, words = [], end }: {
  /** Name of the record. */
  name: string;
  all: Moment[];
  n: number;
  words?: string[];
  end?: ReactNode;
}) {
  const [wish, setWish] = useState<"picture" | "text">("picture");
  const now = all[n];
  if (!now) return null;
  const t = pageAt(all, n);
  // A place that was found is in the text.
  const hit = words.length > 0 && t.text !== null && words.some((w) => t.text!.toLowerCase().includes(w));
  const form = t.picture && (t.text === null || (wish === "picture" && !hit)) ? "picture" : "text";
  const host = plain(hostOf(t.url ?? ""));
  return (
    <Gasket
      hold="off"
      url={t.url ?? ""}
      tabs={[{ id: 0, name: plain(t.title) || host || "No page", active: true }]}
      bar={
        <>
          <Icon name="hist" />
          <span>As it was at {timeOf(now.at, true)}</span>
          <span className="sp" />
          <Seg
            label="What to show"
            value={form}
            set={setWish}
            of={[
              { value: "picture", name: <><Icon name="pic" />Picture</>, disabled: !t.picture, title: t.picture ? undefined : "There is no picture of this moment" },
              { value: "text", name: <><Icon name="text" />Text the agent got</>, disabled: t.text === null },
            ]}
          />
          {end}
        </>
      }
    >
      {form === "picture" ? (
        <Shot name={name} entry={t.picture!.entry} spot={t.picture!.spot} alt="The page at this moment" />
      ) : t.text === null ? (
        <p className="empty">The agent was shown nothing at this moment.</p>
      ) : (
        <pre className="shown" dir="auto" tabIndex={0}>{t.failed && <b className="failed">It did not work. The agent was told:{"\n\n"}</b>}<Marked text={plain(t.text)} words={words} /></pre>
      )}
    </Gasket>
  );
}
