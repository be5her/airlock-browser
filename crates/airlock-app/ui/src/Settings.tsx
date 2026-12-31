import { type FormEvent, type ReactNode, useEffect, useState } from "react";
import { SiteTags } from "./Accounts";
import { api, type Overview, type Providers, type Settings as Stored, type Work } from "./api";
import type { Go, Section } from "./go";
import { Icon, type IconName } from "./icons";
import { AiProviders } from "./Providers";
import { ago, plain } from "./text";
import { Band, Btn, Copy, Field, Outcome, Secret, Switch, Tag, useAsking, useTask } from "./ui";
import { Updates } from "./Updates";
import type { Past } from "./usePast";
import { count, type Lang, rich, setLang, t, type Text } from "./i18n";

const SECTIONS: [Section, IconName, Text][] = [
  ["ai", "chip", "AI providers"],
  ["outside", "plug", "Outside agents"],
  ["language", "text", "Language"],
  ["passphrase", "lock", "Passphrase"],
  ["browser", "globe", "Browser"],
  ["history", "hist", "History"],
  ["updates", "again", "Updates"],
];

const Head = ({ name, children }: { name: string; children?: ReactNode }) => (
  <div>
    <h1 className="h1">{name}</h1>
    {children && <p className="m2">{children}</p>}
  </div>
);

function Outside({ o }: { o: Overview }) {
  const config = JSON.stringify({ mcpServers: { airlock: { command: o.cli, args: ["mcp"] } } }, null, 2);
  const line = `claude mcp add airlock -- "${o.cli}" mcp`;
  const outside = o.sessions.filter((s) => s.task === null);
  return (
    <div className="col gap18">
      <Head name={t("Outside agents")}>{t("Agents you already use can open sessions here. Their questions still come to you.")}</Head>
      {!o.cliFound && <Band kind="no" icon="warn" alert>{rich("<b>The airlock command is missing.</b> It should be at {path}. Install Airlock again to get it back.", { path: o.cli })}</Band>}
      {o.clients.length > 0 && (
        <div className="plate">
          {o.clients.map((c, i) => {
            const open = outside.filter((s) => s.agent === c.name).length;
            return (
              <div className="srow" key={i}>
                <div className="row"><Icon name="plug" /><b>{plain(c.name)}</b><Tag kind="ok" icon="ok">{t("Connected")}</Tag></div>
                <span className="s m2">{open > 0 && `${count(open, "session open", "sessions open")}${t(", ")}`}{c.idle < 60 ? t("last seen now") : t("last seen {when}", { when: ago(c.idle) })}</span>
              </div>
            );
          })}
        </div>
      )}
      <section className="col gap7">
        <div className="row"><h2 className="h3">{t("Claude Code")}</h2><span className="m2 grow">{t("Run this once in a terminal")}</span><Copy text={line} /></div>
        <pre className="code" tabIndex={0}>{line}</pre>
      </section>
      <section className="col gap7">
        <div className="row"><h2 className="h3">{t("Any other MCP client")}</h2><span className="m2 grow">{t("Add this to its configuration")}</span><Copy text={config} /></div>
        <pre className="code" tabIndex={0}>{config}</pre>
      </section>
      <p className="row m2 top0"><Icon name="shield" /><span>{t("An outside agent can see the names of your accounts, never their logins. Each account's own rule decides what it may do there.")}</span></p>
    </div>
  );
}

function Passphrase({ o, refresh }: { o: Overview; refresh: () => void }) {
  const [doing, setDoing] = useState<"set" | "remove" | null>(null);
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [again, setAgain] = useState("");
  const task = useTask(refresh);
  const close = () => {
    setDoing(null);
    setCurrent("");
    setNext("");
    setAgain("");
  };
  const removing = doing === "remove";
  const differs = again !== "" && next !== again;
  const ready = (!o.passphrase || current !== "") && (removing || (next !== "" && next === again)) && !task.busy;
  const save = async (e: FormEvent) => {
    e.preventDefault();
    if (!ready) return;
    const done = await task.run(async () => {
      await api.setPassphrase(o.passphrase ? current : null, removing ? null : next);
      return removing ? t("The passphrase is removed.") : t("The passphrase is set. Nobody can recover it, so keep it safe.");
    });
    if (done) close();
  };
  const name = removing ? t("Remove the passphrase") : o.passphrase ? t("Change the passphrase") : t("Set a passphrase");
  return (
    <div className="col gap18">
      <Head name={t("Passphrase")}>{t("With a passphrase, accounts, conversations, API keys and history stay closed after each start until you enter it.")}</Head>
      <Outcome of={task} />
      <div className="plate">
        <div className="srow">
          <div>
            <b>{o.passphrase ? t("A passphrase is set") : t("No passphrase is set")}</b>
            <small>
              {o.passphrase
                ? t("Without it, not even other programs that run as you can open what Airlock keeps.")
                : t("Everything is encrypted with a key in your system's credential store. Other programs that run as you could ask for it as well.")}
            </small>
          </div>
          {o.locked ? <Tag icon="lock">{t("Locked")}</Tag> : o.passphrase ? (
            <>
              <Btn onClick={() => { close(); setDoing("set"); }}>{t("Change")}</Btn>
              <Btn kind="dano" onClick={() => { close(); setDoing("remove"); }}>{t("Remove")}</Btn>
              <Btn kind="pri" icon="lock" onClick={() => void task.run(api.lock)}>{t("Lock now")}</Btn>
            </>
          ) : (
            <Btn kind="pri" icon="lock" onClick={() => setDoing("set")}>{t("Set a passphrase")}</Btn>
          )}
        </div>
      </div>
      {o.locked && <p className="m2">{t("Unlock Airlock to change it.")}</p>}
      {doing && !o.locked && (
        <form className="plate pad col gap14 slim" onSubmit={save}>
          <h2 className="h3">{name}</h2>
          {o.passphrase && <Field name={t("Current passphrase")}><Secret autoFocus value={current} set={setCurrent} /></Field>}
          {!removing && (
            <>
              <Field name={o.passphrase ? t("New passphrase") : t("Passphrase")} about={t("A few words are easier to remember and harder to guess.")}>
                <Secret autoFocus={!o.passphrase} value={next} set={setNext} />
              </Field>
              <Field name={t("Once more")} error={differs && t("The two are not the same yet.")}><Secret value={again} set={setAgain} /></Field>
            </>
          )}
          <div className="row">
            <Btn kind={!ready ? "off" : removing ? "dan" : "pri"} type="submit" disabled={!ready}>{removing ? t("Remove it") : o.passphrase ? t("Change passphrase") : t("Set passphrase")}</Btn>
            <Btn kind="qt" onClick={close}>{t("Cancel")}</Btn>
          </div>
        </form>
      )}
      <Band kind="warn" icon="warn">{rich("<b>Nobody can recover a passphrase.</b> If you lose it, accounts and history have to be set up again.")}</Band>
    </div>
  );
}

/** Settings that count only once the browser starts again. */
function Stale({ o, refresh }: { o: Overview; refresh: () => void }) {
  const task = useTask(refresh);
  if (!o.stale) return null;
  const n = o.sessions.length;
  return (
    <>
      <Outcome of={task} />
      <Band kind="warn" icon="warn" actions={<Btn kind="sm" disabled={task.busy} onClick={() => void task.run(api.applySettings)}>{task.busy ? t("Restarting…") : t("Restart now")}</Btn>}>
        <b>{t("The new settings need a restart of the browser.")}</b> {n > 0 ? (n === 1 ? t("That ends the open session. Logins are saved.") : t("That ends {n} open sessions. Logins are saved.", { n })) : t("No session is open, so nothing is lost.")}
      </Band>
    </>
  );
}

/** Each language by its own name, for those who cannot read the other one. */
const LANGUAGES: [Lang, string, string][] = [["en", "English", "ltr"], ["ar", "العربية", "rtl"]];

function Language({ o, refresh }: { o: Overview; refresh: () => void }) {
  const task = useTask(refresh);
  const set = (l: Lang | null) => void task.run(async () => setLang(await api.setLanguage(l)));
  const own = o.settings.language;
  return (
    <div className="col gap18">
      <Head name={t("Language")}>{t("For Airlock itself. Websites stay in their own language.")}</Head>
      <Outcome of={task} />
      <div className="plate" role="radiogroup" aria-label={t("Language")}>
        <label className="srow">
          <input type="radio" name="language" checked={own === null} disabled={task.busy} onChange={() => set(null)} />
          <div><b>{t("Like this computer")}</b><small>{t("Arabic if the system is in Arabic, or else English.")}</small></div>
        </label>
        {LANGUAGES.map(([l, name, dir]) => (
          <label className="srow" key={l}>
            <input type="radio" name="language" checked={own === l} disabled={task.busy} onChange={() => set(l)} />
            <div><b lang={l} dir={dir}>{name}</b></div>
          </label>
        ))}
      </div>
      <p className="row m2 top0"><Icon name="agent" /><span>{t("Agents here answer in the language you write in, whatever is chosen here. If that is not clear, they use this one.")}</span></p>
    </div>
  );
}

function useSaving(o: Overview, refresh: () => void) {
  const task = useTask(refresh);
  return { task, save: (some: Partial<Stored>) => task.run(() => api.saveSettings({ ...o.settings, ...some })) };
}

function Browser({ o, refresh }: { o: Overview; refresh: () => void }) {
  const { task, save } = useSaving(o, refresh);
  const { chrome, blockTrackers, privateHosts } = o.settings;
  const [path, setPath] = useState(chrome ?? "");
  // What was typed is not lost, but a saved path may look different.
  useEffect(() => setPath(chrome ?? ""), [chrome]);
  const changed = path.trim() !== (chrome ?? "");
  return (
    <div className="col gap18">
      <Head name={t("Browser")} />
      <Outcome of={task} />
      <div className="plate">
        <div className="srow">
          <div><b>{t("Block trackers and ads")}</b><small>{t("Pages load faster and agents read less noise.")}</small></div>
          <Switch label={t("Block trackers and ads")} on={blockTrackers} disabled={task.busy} set={(on) => void save({ blockTrackers: on })} />
        </div>
        <div className="srow">
          <div>
            <b>{t("Hosts in your own network that agents may open")}</b>
            <small>{t("All others in your network stay closed to them.")}</small>
            <SiteTags sites={privateHosts} set={(privateHosts) => void save({ privateHosts })} busy={task.busy} add={t("Add a host")} />
          </div>
        </div>
        <form className="srow" onSubmit={(e) => { e.preventDefault(); void save({ chrome: path.trim() || null }); }}>
          <div><b>{t("Path to Chrome")}</b><small>{t("Empty means the one that Airlock finds by itself.")}</small></div>
          <span className="in mono path0"><input aria-label={t("Path to Chrome")} dir="ltr" spellCheck={false} value={path} placeholder={t("Found automatically")} onChange={(e) => setPath(e.target.value)} /></span>
          {changed && <Btn kind="pri" type="submit" disabled={task.busy}>{t("Save")}</Btn>}
        </form>
      </div>
      <Stale o={o} refresh={refresh} />
    </div>
  );
}

function History({ o, refresh, past, go }: { o: Overview; refresh: () => void; past: Past; go: Go }) {
  const { task, save } = useSaving(o, refresh);
  const { historyDays } = o.settings;
  const [days, setDays] = useState(String(historyDays));
  useEffect(() => setDays(String(historyDays)), [historyDays]);
  const [asking, ask] = useAsking();
  const typed = /^\d{1,4}$/.test(days.trim()) && Number(days) <= 3650 ? Number(days) : null;
  const sessions = past.history?.sessions ?? [];
  const closed = sessions.filter((p) => !p.open).length;
  const keep = () => {
    if (typed === null) return;
    // Less time deletes something, and that cannot be undone.
    if (typed >= historyDays) return void save({ historyDays: typed });
    ask({
      title: typed ? t("Keep only {days}?", { days: count(typed, "day") }) : t("Turn the history off?"),
      about: <p>{typed ? t("Older sessions and conversations are deleted for good.") : t("Nothing new is recorded, and conversations are not kept. What is stored now stays until you delete it.")}</p>,
      yes: typed ? t("Keep less") : t("Turn it off"), no: t("Leave it as it is"), icon: "hist",
      onYes: () => void save({ historyDays: typed }),
    });
  };
  return (
    <div className="col gap18">
      <Head name={t("History")}>{t("What agents did and saw, step by step, what you answered, and your conversations with the agents here.")}</Head>
      <Outcome of={task} />
      <div className="plate">
        <form className="srow" onSubmit={(e) => { e.preventDefault(); keep(); }}>
          <div><b>{t("Keep history for")}</b><small>{t("Older sessions and conversations are deleted. 0 turns the history off.")}</small></div>
          <span className={typed === null ? "in days bad" : "in days"}><input aria-label={t("Days to keep the history")} inputMode="numeric" value={days} onChange={(e) => setDays(e.target.value)} /></span>
          {t("days")}
          {typed !== historyDays && <Btn kind={typed === null ? "off" : "pri"} type="submit" disabled={typed === null || task.busy}>{t("Save")}</Btn>}
        </form>
        {!o.locked && (
          <div className="srow">
            <div><b>{t("Stored now")}</b><small>{past.history ? t("{sessions}, encrypted", { sessions: count(sessions.length, "session") }) : t("Reading…")}</small></div>
            {sessions.length > 0 && <Btn onClick={() => go.history({})}>{t("Look at it")}</Btn>}
            <Btn
              kind={closed ? "dano" : "off"} disabled={!closed || task.busy}
              onClick={() => ask({
                title: t("Delete the history?"),
                about: (
                  <>
                    <p>{closed === 1
                      ? t("The record of the closed session is deleted for good, and so are the conversations that have ended.")
                      : t("The records of all {n} closed sessions are deleted for good, and so are the conversations that have ended.", { n: closed })}</p>
                    <p className="m2">{t("Accounts stay as they are.")}</p>
                  </>
                ),
                yes: t("Delete all of it"), no: t("Keep it"), icon: "del",
                onYes: () => void task.run(async () => {
                  await api.clearHistory();
                  await past.reload();
                  return t("The history is deleted.");
                }),
              })}
            >
              {t("Delete history…")}
            </Btn>
          </div>
        )}
      </div>
      <Stale o={o} refresh={refresh} />
      {asking}
    </div>
  );
}

export function Settings({ o, providers, work, past, section, refresh, go }: {
  o: Overview;
  providers: Providers | null;
  work: Work | null;
  past: Past;
  section: Section;
  refresh: () => void;
  go: Go;
}) {
  return (
    <div className="main">
      <nav className="setn" aria-label={t("Settings")}>
        <p className="h2">{t("Settings")}</p>
        {SECTIONS.map(([id, icon, name]) => (
          <button key={id} type="button" className={id === section ? "on" : ""} aria-current={id === section ? "page" : undefined} onClick={() => go.settings(id)}>
            <Icon name={icon} />{t(name)}
          </button>
        ))}
      </nav>
      <div className="setc" key={section}>
        {section === "ai" && (
          o.locked ? <Head name={t("AI providers")}>{t("Unlock Airlock to see and change them. The keys are encrypted with your logins.")}</Head>
          : providers ? <AiProviders all={providers} troubles={work?.troubles ?? {}} tasks={work?.tasks ?? []} refresh={refresh} go={go} clients={o.clients.length} />
          : <p className="empty">{t("Reading the settings…")}</p>
        )}
        {section === "outside" && <Outside o={o} />}
        {section === "language" && <Language o={o} refresh={refresh} />}
        {section === "passphrase" && <Passphrase o={o} refresh={refresh} />}
        {section === "browser" && <Browser o={o} refresh={refresh} />}
        {section === "history" && <History o={o} refresh={refresh} past={past} go={go} />}
        {section === "updates" && <Updates u={o.update} refresh={refresh} sessions={o.sessions.length} />}
      </div>
    </div>
  );
}
