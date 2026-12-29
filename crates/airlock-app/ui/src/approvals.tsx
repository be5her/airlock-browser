import { StrictMode, useCallback, useState } from "react";
import { createRoot } from "react-dom/client";
import { api, useEvent, useLive } from "./api";
import { Question } from "./Question";
import "./styles.css";

function Approvals() {
  const [pending] = useLive(api.pending, 5000);
  // Counts how often the window came up. Each time the question starts over, so that
  // its buttons stay off for a moment.
  const [shown, setShown] = useState(1);
  useEvent("hidden", useCallback(() => setShown((n) => -Math.abs(n)), []));
  useEvent("asked", useCallback(() => setShown((n) => Math.abs(n) + 1), []));
  const q = pending?.[0];
  if (!q || shown < 0) return <p className="empty">Nothing to answer.</p>;
  return (
    <main className="approvals">
      {pending.length > 1 && <p className="count">1 of {pending.length} questions</p>}
      <Question key={`${q.id} ${shown}`} q={q} onOpen={() => void api.showSession(q.session)} />
    </main>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Approvals />
  </StrictMode>,
);
