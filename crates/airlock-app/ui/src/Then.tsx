import { type ReactNode, useEffect, useState } from "react";
import { api } from "./api";
import { Icon } from "./icons";
import { type Moment, pageAt } from "./moments";
import { Gasket } from "./Screen";
import { hostOf, plain, timeOf } from "./text";
import { Marked, Seg } from "./ui";
import { t } from "./i18n";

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
  if (failed) return <p className="empty">{t("The picture cannot be read.")}</p>;
  if (!data) return <p className="empty">{t("Loading the picture…")}</p>;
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
  const then = pageAt(all, n);
  // A place that was found is in the text.
  const hit = words.length > 0 && then.text !== null && words.some((w) => then.text!.toLowerCase().includes(w));
  const form = then.picture && (then.text === null || (wish === "picture" && !hit)) ? "picture" : "text";
  const host = plain(hostOf(then.url ?? ""));
  return (
    <Gasket
      hold="off"
      url={then.url ?? ""}
      tabs={[{ id: 0, name: plain(then.title) || host || t("No page"), active: true }]}
      bar={
        <>
          <Icon name="hist" />
          <span>{t("As it was at {time}", { time: timeOf(now.at, true) })}</span>
          <span className="sp" />
          <Seg
            label={t("What to show")}
            value={form}
            set={setWish}
            of={[
              { value: "picture", name: <><Icon name="pic" />{t("Picture")}</>, disabled: !then.picture, title: then.picture ? undefined : t("There is no picture of this moment") },
              { value: "text", name: <><Icon name="text" />{t("Text the agent got")}</>, disabled: then.text === null },
            ]}
          />
          {end}
        </>
      }
    >
      {form === "picture" ? (
        <Shot name={name} entry={then.picture!.entry} spot={then.picture!.spot} alt={t("The page at this moment")} />
      ) : then.text === null ? (
        <p className="empty">{t("The agent was shown nothing at this moment.")}</p>
      ) : (
        <pre className="shown" dir="auto" tabIndex={0}>{then.failed && <b className="failed">{t("It did not work. The agent was told:")}{"\n\n"}</b>}<Marked text={plain(then.text)} words={words} /></pre>
      )}
    </Gasket>
  );
}
