import { api, type Update } from "./api";
import { Icon } from "./icons";
import { plain, since } from "./text";
import { type Asking, Band, Btn, Link, Outcome, Switch, useAsking, useTask } from "./ui";
import { appSays, t } from "./i18n";

type Props = { u: Update; refresh: () => void; sessions: number };

function useUpdate(refresh: () => void) {
  const task = useTask(refresh);
  return { task, run: (f: () => Promise<void>) => void task.run(f) };
}

const restart = (u: Update, sessions: number, run: (f: () => Promise<void>) => void): Asking => ({
  title: t("Restart to install Airlock {version}?", { version: u.version }),
  about: <p>{sessions === 0 ? t("Logins are saved.") : sessions === 1 ? t("The open session ends. Logins are saved.") : t("{n} open sessions end. Logins are saved.", { n: sessions })}</p>,
  yes: t("Restart now"), no: t("Later"), icon: "again", mild: true,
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
    available: u.installable ? t("Update to {version}", { version: u.version }) : t("Airlock {version} is available", { version: u.version }),
    downloading: t("Downloading {version}, {percent}%", { version: u.version ?? "", percent: u.percent ?? 0 }),
    ready: t("Restart to install {version}", { version: u.version }),
    installing: t("Installing {version}…", { version: u.version }),
  }[u.status as "available"];
  if (!long) return null;
  const error = task.error && appSays(plain(task.error));
  const short = { available: t("Update"), downloading: `${u.percent ?? 0}%`, ready: t("Restart"), installing: t("Installs") }[u.status as "available"];
  return (
    <>
      <button type="button" className="nav upd" disabled={task.busy || !act} title={error ?? long} onClick={act}>
        <Icon name={u.status === "ready" ? "again" : "down"} />
        <span>{narrow ? short : long}{!narrow && error && <small>{error}</small>}</span>
      </button>
      {asking}
    </>
  );
}

export function Updates({ u, refresh, sessions }: Props) {
  const { task, run } = useUpdate(refresh);
  const [asking, ask] = useAsking();
  const said = {
    idle: t("Airlock has not looked for updates yet."),
    checking: t("Looking for updates…"),
    latest: t("This is the latest version."),
    available: t("Airlock {version} is available.", { version: u.version }),
    downloading: t("Airlock {version} is downloading", { version: u.version }),
    ready: t("Airlock {version} is downloaded. It is installed when you restart or quit Airlock.", { version: u.version }),
    installing: t("Installing {version}…", { version: u.version }),
  }[u.status];
  const offered = u.status === "available" || u.status === "ready";
  const error = task.error ?? u.error;
  return (
    <div className="updates col gap14">
      <div>
        <h1 className="h1">{t("Updates")}</h1>
        <p className="m2">{t("You have Airlock {version}.", { version: u.current })}</p>
      </div>
      {error ? <Band kind="no" icon="warn" alert>{appSays(plain(error))}</Band> : <Outcome of={task} />}
      {u.note && <Band icon="help">{appSays(u.note)}</Band>}
      {u.supported && (
        <div className="plate">
          <div className="srow">
            <div role="status">
              <b>{said}</b>
              {u.status === "downloading" && (
                <>
                  <progress max={100} value={u.percent ?? 0} aria-label={t("Download")} />
                  <small>{t("{n} percent. You can go on working.", { n: u.percent ?? 0 })}</small>
                </>
              )}
              {u.status === "latest" && u.checked !== null && <small>{t("Checked {when}.", { when: since(u.checked) })}</small>}
              {u.status === "ready" && sessions > 0 && <small>{t("Open sessions end, logins are saved.")}</small>}
              {offered && <small><Link onClick={() => run(api.openRelease)}>{t("What is new")}</Link></small>}
            </div>
            {(u.status === "idle" || u.status === "latest" || u.status === "available") && (
              <Btn icon="again" disabled={task.busy} onClick={() => run(api.checkUpdates)}>{t("Check for updates")}</Btn>
            )}
            {u.status === "available" && u.installable && (
              <Btn kind="pri" icon="down" disabled={task.busy} onClick={() => run(api.downloadUpdate)}>{t("Download {version}", { version: u.version ?? "" })}</Btn>
            )}
            {u.status === "available" && !u.installable && (
              <Btn kind="pri" icon="ext" onClick={() => run(api.openRelease)}>{t("Get {version} from GitHub", { version: u.version ?? "" })}</Btn>
            )}
            {u.status === "ready" && <Btn kind="pri" icon="again" onClick={() => ask(restart(u, sessions, run))}>{t("Restart to install {version}", { version: u.version ?? "" })}</Btn>}
          </div>
        </div>
      )}
      {u.betaSupported && (
        <div className="plate">
          <div className="srow">
            <div>
              <b>{t("Get beta builds")}</b>
              <small>
                {u.beta
                  ? t("Turning this off keeps the version you have until a newer stable release is out.")
                  : t("Get builds of the latest changes before they reach a stable release.")}
              </small>
            </div>
            <Switch
              label={t("Get beta builds")}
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
