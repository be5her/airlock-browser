import { StrictMode, useCallback, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { api, type Note, useEvent } from "./api";
import { Icon } from "./icons";
import { plain } from "./text";
import { Btn } from "./ui";
import "./styles.css";

const SAID = { finished: "Finished", wrote: "Wrote to you", stopped: "Stopped" };

function Notice() {
  const [note, setNote] = useState<Note | null>(null);
  const read = useCallback(() => void api.note().then(setNote, () => {}), []);
  useEffect(read, [read]);
  useEvent("noted", read);
  if (!note) return null;
  const { kind } = note;
  return (
    <main className="note" role="status">
      <span className={`ic-b ${kind}`}><Icon name={kind === "finished" ? "ok" : kind === "wrote" ? "agent" : "warn"} /></span>
      <div className="grow">
        <b className="two-lines" dir="auto">{SAID[kind]}: {plain(note.name)}</b>
        <p className="s m2 two-lines" dir="auto">{plain(note.text)}</p>
        <Btn kind="sm" onClick={() => void api.closeNote(true)}>
          {kind === "finished" ? "Read the result" : kind === "wrote" ? "Read and answer" : "See what happened"}
        </Btn>
      </div>
      <Btn kind="sm qt" icon="x" label="Close" onClick={() => void api.closeNote(false)} />
    </main>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Notice />
  </StrictMode>,
);
