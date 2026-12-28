import { useCallback, useEffect, useState } from "react";
import { type Answer, api, type Kind, type Pending, type Picture, useEvent } from "./api";
import { plain, size } from "./text";

const KINDS: Record<Kind, string> = {
  payment: "pay or order",
  delete: "delete something",
  send: "send or publish something",
  security: "change security or access",
  grant: "grant access",
  "sign-out": "sign out",
  change: "change something",
  upload: "upload files",
  handoff: "your help",
};

/** Long enough that a click meant for something else does not answer. */
const PAUSE = 700;

/** False for a moment after the question appeared, or its window did. */
function useReady() {
  const [since, setSince] = useState(() => Date.now());
  const [ready, setReady] = useState(false);
  useEvent("asked", useCallback(() => setSince(Date.now()), []));
  useEffect(() => {
    setReady(false);
    const t = setTimeout(() => setReady(true), PAUSE);
    return () => clearTimeout(t);
  }, [since]);
  return ready;
}

/** One question. Give it the question's id as `key`. */
export function Question({ q, onOpen }: { q: Pending; onOpen?: () => void }) {
  const ready = useReady();
  const [picture, setPicture] = useState<Picture | null>(null);
  const [sent, setSent] = useState(false);
  useEffect(() => {
    api.picture(q.id).then(setPicture, () => {});
  }, [q.id]);

  const answer = (a: Answer) => {
    setSent(true);
    api.answer(q.id, a).catch(() => setSent(false));
  };
  const off = !ready || sent;
  const handoff = q.kind === "handoff";
  const repeatable = q.kind !== null && q.kind !== "upload" && !handoff;
  const { label, fields, context } = q.page;

  return (
    <article className="question">
      <div className="question-body">
        <p className="where">
          <strong>{plain(q.host) || "a page without an address"}</strong>
          {q.account ? <> as <strong>{plain(q.account)}</strong></> : " without an account"}
        </p>
        <h1>
          The agent {handoff ? "needs" : "wants to"}{" "}
          <span className={`kind kind-${q.kind}`}>{q.kind ? KINDS[q.kind] : "go on"}</span>
        </h1>
        {!handoff && (
          <p>
            Step: {plain(q.action)}
            {label && <> “<bdi>{plain(label)}</bdi>”</>}
          </p>
        )}

        {q.message && (
          <section className="said">
            <h2>The agent writes</h2>
            <p dir="auto">{plain(q.message)}</p>
          </section>
        )}
        {q.files.length > 0 && (
          <section>
            <h2>Files that would leave this computer</h2>
            <ul className="files">
              {q.files.map((f) => (
                <li key={f.path}>
                  <span dir="ltr">{plain(f.path)}</span> <small>{size(f.size)}</small>
                </li>
              ))}
            </ul>
          </section>
        )}
        {(context || fields.length > 0) && (
          <section className="said">
            <h2>The page says</h2>
            {fields.length > 0 && (
              <dl>
                {fields.map(([name, value], i) => (
                  <div key={i}>
                    <dt dir="auto">{plain(name) || "(no name)"}</dt>
                    <dd dir="auto">{plain(value) || "(empty)"}</dd>
                  </div>
                ))}
              </dl>
            )}
            {context && <p className="context" dir="auto">{plain(context)}</p>}
          </section>
        )}
        {picture && (
          <figure>
            <img src={`data:image/jpeg;base64,${picture.data}`} alt="The page when the agent asked" />
            {picture.spot && (
              <i style={{ left: `${picture.spot[0] * 100}%`, top: `${picture.spot[1] * 100}%` }} />
            )}
          </figure>
        )}
        <p className="fine">
          {q.goal && <>The agent says this session is for: “{plain(q.goal)}”. </>}
          <span className="address">{plain(q.url)}</span>
        </p>
      </div>
      <footer>
        {!q.waiting && (
          <p className="fine">
            The agent has stopped waiting. Your answer counts if it tries this again within two
            minutes.
          </p>
        )}
        <div className="buttons">
          <button className="deny" disabled={off} onClick={() => answer("deny")}>
            {handoff ? "I won't do this" : "Don't allow"}
          </button>
          {repeatable && (
            <button disabled={off} onClick={() => answer("allow-session")}>
              Allow all of this kind here
            </button>
          )}
          {handoff && onOpen && (
            <button disabled={off} onClick={onOpen}>Open the page</button>
          )}
          <button className="primary" disabled={off} onClick={() => answer("allow-once")}>
            {handoff ? "Done, go on" : "Allow once"}
          </button>
        </div>
        {repeatable && (
          <p className="fine">
            “All of this kind” lasts until the session ends, on {plain(q.host)} only.
          </p>
        )}
      </footer>
    </article>
  );
}
