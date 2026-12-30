import { api, type Update } from "./api";
import { Icon } from "./icons";
import { plain, since } from "./text";
import { type Asking, Band, Btn, Link, Outcome, Switch, useAsking, useTask } from "./ui";

type Props = { u: Update; refresh: () => void; sessions: number };

function useUpdate(refresh: () => void) {
  const task = useTask(refresh);
  return { task, run: (f: () => Promise<void>) => void task.run(f) };
}

const restart = (u: Update, sessions: number, run: (f: () => Promise<void>) => void): Asking => ({
  title: `Restart to install Airlock ${u.version}?`,
  about: <p>{sessions ? `${sessions === 1 ? "The open session ends" : `${sessions} open sessions end`}. ` : ""}Logins are saved.</p>,
  yes: "Restart now", no: "Later", icon: "again", mild: true,
  onYes: () => run(api.installUpdate),
});

/** In the sidebar, only while there is something to install. */
export function UpdateItem({ u, refresh, sessions, narrow }: Props & { narrow: boolean }) {
  const { task, run } = useUpdate(refresh);
  const [asking, ask] = useAsking();
  const act = {
    available: () => run(u.installable ? api.downloadUpdate : api.openRelease),
    ready: () => ask(restart(u, sessions, run)),
  }[u.status as "available" | "ready"];
  const long = {
    available: u.installable ? `Update to ${u.version}` : `Airlock ${u.version} is available`,
    downloading: `Downloading ${u.version}, ${u.percent ?? 0}%`,
    ready: `Restart to install ${u.version}`,
    installing: `Installing ${u.version}…`,
  }[u.status as "available"];
  if (!long) return null;
  const short = { available: "Update", downloading: `${u.percent ?? 0}%`, ready: "Restart", installing: "Installs" }[u.status as "available"];
  return (
    <>
      <button type="button" className="nav upd" disabled={task.busy || !act} title={task.error ?? long} onClick={act}>
        <Icon name={u.status === "ready" ? "again" : "down"} />
        <span>{narrow ? short : long}{!narrow && task.error && <small>{task.error}</small>}</span>
      </button>
      {asking}
    </>
  );
}

export function Updates({ u, refresh, sessions }: Props) {
  const { task, run } = useUpdate(refresh);
  const [asking, ask] = useAsking();
  const said = {
    idle: "Airlock has not looked for updates yet.",
    checking: "Looking for updates…",
    latest: "This is the latest version.",
    available: `Airlock ${u.version} is available.`,
    downloading: `Airlock ${u.version} is downloading`,
    ready: `Airlock ${u.version} is downloaded. It is installed when you restart or quit Airlock.`,
    installing: `Installing ${u.version}…`,
  }[u.status];
  const offered = u.status === "available" || u.status === "ready";
  const error = task.error ?? u.error;
  return (
    <div className="updates col gap14">
      <div>
        <h1 className="h1">Updates</h1>
        <p className="m2">You have Airlock {u.current}.</p>
      </div>
      {error ? <Band kind="no" icon="warn" alert>{plain(error)}</Band> : <Outcome of={task} />}
      {u.note && <Band icon="help">{u.note}</Band>}
      {u.supported && (
        <div className="plate">
          <div className="srow">
            <div role="status">
              <b>{said}</b>
              {u.status === "downloading" && (
                <>
                  <progress max={100} value={u.percent ?? 0} aria-label="Download" />
                  <small>{u.percent ?? 0} percent. You can go on working.</small>
                </>
              )}
              {u.status === "latest" && u.checked !== null && <small>Checked {since(u.checked)}.</small>}
              {u.status === "ready" && sessions > 0 && <small>Open sessions end, logins are saved.</small>}
              {offered && <small><Link onClick={() => run(api.openRelease)}>What is new</Link></small>}
            </div>
            {(u.status === "idle" || u.status === "latest" || u.status === "available") && (
              <Btn icon="again" disabled={task.busy} onClick={() => run(api.checkUpdates)}>Check for updates</Btn>
            )}
            {u.status === "available" && u.installable && (
              <Btn kind="pri" icon="down" disabled={task.busy} onClick={() => run(api.downloadUpdate)}>Download {u.version}</Btn>
            )}
            {u.status === "available" && !u.installable && (
              <Btn kind="pri" icon="ext" onClick={() => run(api.openRelease)}>Get {u.version} from GitHub</Btn>
            )}
            {u.status === "ready" && <Btn kind="pri" icon="again" onClick={() => ask(restart(u, sessions, run))}>Restart to install {u.version}</Btn>}
          </div>
        </div>
      )}
      {u.betaSupported && (
        <div className="plate">
          <div className="srow">
            <div>
              <b>Get beta builds</b>
              <small>
                {u.beta
                  ? "Turning this off keeps the version you have until a newer stable release is out."
                  : "Get builds of the latest changes before they reach a stable release."}
              </small>
            </div>
            <Switch
              label="Get beta builds"
              on={u.beta}
              disabled={task.busy || u.status === "downloading" || u.status === "installing"}
              set={(on) => run(() => api.setBetaBuilds(on))}
            />
          </div>
        </div>
      )}
      {asking}
    </div>
  );
}
