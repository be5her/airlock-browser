import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { api, useLive } from "./api";
import { Question } from "./Question";
import "./styles.css";

function Approvals() {
  const [pending] = useLive(api.pending, 5000);
  const q = pending?.[0];
  if (!q) return <p className="empty">Nothing to answer.</p>;
  return (
    <main className="approvals">
      {pending.length > 1 && <p className="count">1 of {pending.length} questions</p>}
      <Question key={q.id} q={q} onOpen={() => void api.showSession(q.session)} />
    </main>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Approvals />
  </StrictMode>,
);
