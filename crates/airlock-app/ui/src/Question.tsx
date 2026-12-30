import { useEffect, useState } from "react";
import { type Answer, api, type Kind, type Pending, type Picture } from "./api";
import { plain, size } from "./text";
import { Confirm } from "./ui";

export const KINDS: Record<Kind, string> = {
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

/** Kinds the user can agree to all at once. The engine knows no others either. */
const REPEATS: Kind[] = ["delete", "send", "sign-out", "change"];

/** Long enough that a click meant for something else does not answer. */
const PAUSE = 700;

/** False for a moment after the question appeared. */
function useReady() {
  const [ready, setReady] = useState(false);
  useEffect(() => {
    const t = setTimeout(() => setReady(true), PAUSE);
    return () => clearTimeout(t);
  }, []);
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
  const repeatable = REPEATS.includes(q.kind ?? "change");
  const { label, fields, context } = q.page;

  return (
    <article className="question">
      <div className="question-body">
        <p className="where">
          <strong>{plain(q.host) || "a page without an address"}</strong>
          {q.inside && <> in a frame of <strong>{plain(q.inside)}</strong></>}
          {q.account ? <> as <strong>{plain(q.account)}</strong></> : " without an account"}
        </p>
        <h1>
          The agent {handoff ? "needs" : "wants to"}{" "}
          <span className={`kind kind-${q.kind}`}>{q.kind ? KINDS[q.kind] : "go on"}</span>
        </h1>
        {!handoff && <p>Step: {plain(q.action)}</p>}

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
        {(label || context || fields.length > 0) && (
          <section className="said">
            <h2>From the page</h2>
            {label && <p className="label" dir="auto">{plain(label)}</p>}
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
            <Confirm still disabled={off} ask="For the whole session?" yes="Allow all" no="Back" onYes={() => answer("allow-session")}>
              Allow all of this kind here
            </Confirm>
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
