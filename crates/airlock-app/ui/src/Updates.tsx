import { api, type Update } from "./api";
import { since } from "./text";
import { Confirm, Outcome, useTask } from "./ui";

type Props = { u: Update; refresh: () => void };

function useUpdate(refresh: () => void) {
  const task = useTask();
  return { task, run: (f: () => Promise<void>) => void task.run(f).then(refresh) };
}

function Restart({ u, run }: { u: Update; run: (f: () => Promise<void>) => void }) {
  return (
    <Confirm ask="Open sessions end." yes="Restart now" no="Later" onYes={() => run(api.installUpdate)}>
      Restart to install {u.version}
    </Confirm>
  );
}

/** In the sidebar, only while there is something to install. */
export function UpdateItem({ u, refresh }: Props) {
  const { task, run } = useUpdate(refresh);
  if (!["available", "downloading", "ready", "installing"].includes(u.status)) return null;
  return (
    <div className="update">
      {u.status === "available" && (
        <button className="item" disabled={task.busy} onClick={() => run(u.installable ? api.downloadUpdate : api.openRelease)}>
          {u.installable ? `Update to ${u.version}` : `Airlock ${u.version} is available`}
        </button>
      )}
      {u.status === "downloading" && <p className="fine">Downloading {u.version}… {u.percent ?? 0}%</p>}
      {u.status === "ready" && <Restart u={u} run={run} />}
      {u.status === "installing" && <p className="fine">Installing {u.version}…</p>}
      <Outcome of={task} />
    </div>
  );
}

export function UpdatesCard({ u, refresh }: Props) {
  const { task, run } = useUpdate(refresh);
  const said = {
    idle: "",
    checking: "Looking for updates…",
    latest: "This is the latest version.",
    available: `Airlock ${u.version} is available.`,
    downloading: `Downloading ${u.version}… ${u.percent ?? 0}%`,
    ready: `Airlock ${u.version} is downloaded. It is installed when you restart or quit Airlock.`,
    installing: `Installing ${u.version}…`,
  }[u.status];
  const offered = u.status === "available" || u.status === "ready";
  return (
    <section className="card updates">
      <h2>Airlock {u.current}</h2>
      {u.note && <p className="fine">{u.note}</p>}
      {said && (
        <p role="status">
          {said} {u.status === "latest" && u.checked !== null && <small>Checked {since(u.checked)}.</small>}
        </p>
      )}
      {u.status === "downloading" && <progress max={100} value={u.percent ?? 0} aria-label="Download" />}
      {u.supported && (
        <div className="row">
          {(u.status === "idle" || u.status === "latest" || u.status === "available") && (
            <button disabled={task.busy} onClick={() => run(api.checkUpdates)}>Check for updates</button>
          )}
          {u.status === "available" && u.installable && (
            <button className="primary" disabled={task.busy} onClick={() => run(api.downloadUpdate)}>Download {u.version}</button>
          )}
          {u.status === "available" && !u.installable && (
            <button className="primary" onClick={() => run(api.openRelease)}>Get {u.version} from GitHub</button>
          )}
          {u.status === "ready" && <Restart u={u} run={run} />}
          {offered && <button className="quiet" onClick={() => run(api.openRelease)}>Release notes</button>}
        </div>
      )}
      {u.betaSupported && (
        <>
          <label className="check">
            <input
              type="checkbox"
              checked={u.beta}
              disabled={task.busy || u.status === "downloading" || u.status === "installing"}
              onChange={(e) => {
                const on = e.target.checked;
                run(() => api.setBetaBuilds(on));
              }}
            />
            Beta builds
          </label>
          <p className="fine">
            {u.beta
              ? "Turning this off keeps the version you have until a newer stable release is out."
              : "Get builds of the latest changes before they reach a stable release."}
          </p>
        </>
      )}
      <Outcome of={task.error || task.done ? task : { error: u.error, done: null }} />
    </section>
  );
}
