import { StrictMode, useCallback, useState } from "react";
import { createRoot } from "react-dom/client";
import { api, useEvent, useLive } from "./api";
import { TitleBar } from "./frame";
import { Question, Waited } from "./Question";
import { Btn } from "./ui";
import { t, useLang } from "./i18n";
import "./styles.css";

function Approvals() {
  const known = useLang();
  const [pending] = useLive(api.pending, 5000);
  // Counts how often the window came up. Each time the question starts over, so that
  // its buttons stay off for a moment.
  const [shown, setShown] = useState(1);
  const [skipped, setSkipped] = useState(0);
  useEvent("hidden", useCallback(() => setShown((n) => -Math.abs(n)), []));
  useEvent("asked", useCallback(() => setShown((n) => Math.abs(n) + 1), []));
  const all = pending ?? [];
  const at = Math.min(skipped, all.length - 1);
  const q = all[at];
  if (!known) return null;
  if (!q || shown < 0)
    return (
      <div className="app">
        <TitleBar close="Close" />
        <p className="empty">{t("Nothing to answer.")}</p>
      </div>
    );
  const open = () => void api.showSession(q.session);
  return (
    <div className="app">
      <TitleBar asks name={t("Airlock asks")} close={t("Answer later, in the app")}>
        <span className="sp" />
        <span className="light">{t("waiting")} <Waited q={q} /></span>
        {all.length > 1 && (
          <span className="row turn">
            <Btn kind="sm qt" icon="back" label={t("Previous question")} disabled={at === 0} onClick={() => setSkipped(at - 1)} />
            <b>{t("{n} of {all}", { n: at + 1, all: all.length })}</b>
            <Btn kind="sm qt" icon="fwd" label={t("Next question")} disabled={at === all.length - 1} onClick={() => setSkipped(at + 1)} />
          </span>
        )}
      </TitleBar>
      <Question key={`${q.id} ${shown}`} q={q} form="window" open={open} />
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Approvals />
  </StrictMode>,
);
