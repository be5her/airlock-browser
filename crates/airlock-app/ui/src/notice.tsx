import { StrictMode, useCallback, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { api, type Note, useEvent } from "./api";
import { Icon } from "./icons";
import { plain } from "./text";
import { Btn } from "./ui";
import { appSays, t, type Text, useLang } from "./i18n";
import "./styles.css";

const SAID: { [k in Note["kind"]]: Text } = { finished: "Finished: {name}", wrote: "Wrote to you: {name}", stopped: "Stopped: {name}" };

function Notice() {
  const known = useLang();
  const [note, setNote] = useState<Note | null>(null);
  const read = useCallback(() => void api.note().then(setNote, () => {}), []);
  useEffect(read, [read]);
  useEvent("noted", read);
  if (!note || !known) return null;
  const { kind } = note;
  return (
    <main className="note" role="status">
      <span className={`ic-b ${kind}`}><Icon name={kind === "finished" ? "ok" : kind === "wrote" ? "agent" : "warn"} /></span>
      <div className="grow">
        <b className="two-lines" dir="auto">{t(SAID[kind], { name: plain(note.name) })}</b>
        <p className="s m2 two-lines" dir="auto">{kind === "stopped" ? appSays(plain(note.text)) : plain(note.text)}</p>
        <Btn kind="sm" onClick={() => void api.closeNote(true)}>
          {kind === "finished" ? t("Read the result") : kind === "wrote" ? t("Read and answer") : t("See what happened")}
        </Btn>
      </div>
      <Btn kind="sm qt" icon="x" label={t("Close")} onClick={() => void api.closeNote(false)} />
    </main>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Notice />
  </StrictMode>,
);
