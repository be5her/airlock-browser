import { type FormEvent, useState } from "react";
import { api, type Overview } from "./api";
import { words } from "./text";
import { Outcome, useTask } from "./ui";
import { UpdatesCard } from "./Updates";

function Copy({ text }: { text: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () => navigator.clipboard.writeText(text).then(() => setCopied(true), () => {});
  return (
    <div className="copy">
      <pre>{text}</pre>
      <button onClick={copy}>{copied ? "Copied" : "Copy"}</button>
    </div>
  );
}

function Passphrase({ o, refresh }: { o: Overview; refresh: () => void }) {
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [again, setAgain] = useState("");
  const task = useTask();
  const run = async (value: string | null, said: string) => {
    if (value !== null && value !== again) return void task.run(() => Promise.reject("Those were not the same"));
    await task.run(async () => {
      await api.setPassphrase(o.passphrase ? current : null, value);
      return said;
    });
    setCurrent("");
    setNext("");
    setAgain("");
    refresh();
  };
  const set = (e: FormEvent) => {
    e.preventDefault();
    void run(next, "The passphrase is set. There is no way to recover it.");
  };
  const field = (label: string, value: string, set: (v: string) => void) => (
    <label>
      {label}
      <input type="password" autoComplete="off" value={value} onChange={(e) => set(e.target.value)} />
    </label>
  );
  return (
    <form className="card" onSubmit={set}>
      <h2>Passphrase</h2>
      <p>
        {o.passphrase
          ? "Your accounts open only with your passphrase, once after every start."
          : "Logins are encrypted with a key in your system's credential store. With a passphrase, other programs that run as you cannot open them either while they are locked."}
      </p>
      {o.locked ? (
        <p className="fine">Unlock your accounts to change it.</p>
      ) : (
        <>
          {o.passphrase && field("Current passphrase", current, setCurrent)}
          {field(o.passphrase ? "New passphrase" : "Passphrase", next, setNext)}
          {field("Again", again, setAgain)}
          <div className="row">
            <button disabled={task.busy || !next || (o.passphrase && !current)}>
              {o.passphrase ? "Change" : "Set passphrase"}
            </button>
            {o.passphrase && (
              <>
                <button type="button" disabled={task.busy || !current} onClick={() => void run(null, "The passphrase is removed.")}>
                  Remove it
                </button>
                <button type="button" onClick={() => void task.run(api.lock).then(refresh)}>Lock now</button>
              </>
            )}
          </div>
        </>
      )}
      <Outcome of={task} />
    </form>
  );
}

function Browser({ o, refresh }: { o: Overview; refresh: () => void }) {
  const [hosts, setHosts] = useState(o.settings.privateHosts.join("\n"));
  const [chrome, setChrome] = useState(o.settings.chrome ?? "");
  const [block, setBlock] = useState(o.settings.blockTrackers);
  const [days, setDays] = useState(String(o.settings.historyDays));
  const task = useTask();
  const save = async (e: FormEvent) => {
    e.preventDefault();
    await task.run(() =>
      api.saveSettings({
        chrome: chrome.trim() || null,
        privateHosts: words(hosts),
        blockTrackers: block,
        historyDays: Number(days) || 0,
      }),
    );
    refresh();
  };
  return (
    <form className="card" onSubmit={save}>
      <h2>Browser and history</h2>
      <label className="check">
        <input type="checkbox" checked={block} onChange={(e) => setBlock(e.target.checked)} />
        Block trackers and ads
      </label>
      <label>
        Hosts in your own network that agents may open, one per line
        <textarea rows={3} spellCheck={false} value={hosts} placeholder="dev.example.com" onChange={(e) => setHosts(e.target.value)} />
      </label>
      <label>
        Chrome, if it is not found by itself
        <input spellCheck={false} value={chrome} placeholder="Found automatically" onChange={(e) => setChrome(e.target.value)} />
      </label>
      <label>
        Days to keep what agents did. With 0, nothing new is recorded.
        <input type="number" min={0} max={3650} required value={days} onChange={(e) => setDays(e.target.value)} />
      </label>
      <div className="row">
        <button disabled={task.busy}>Save</button>
        {o.stale && (
          <>
            <button type="button" className="primary" disabled={task.busy} onClick={() => void task.run(api.applySettings).then(refresh)}>
              Apply now
            </button>
            <span className="fine">The browser starts again, which ends open sessions.</span>
          </>
        )}
      </div>
      <Outcome of={task} />
    </form>
  );
}

export function SettingsPage({ o, refresh }: { o: Overview; refresh: () => void }) {
  const config = { mcpServers: { airlock: { command: o.cli, args: ["mcp"] } } };
  return (
    <>
      <h1>Settings</h1>
      <section className="card">
        <h2>Connect an agent</h2>
        {!o.cliFound && <p className="error">The airlock command is missing: {o.cli}</p>}
        <p>Claude Code:</p>
        <Copy text={`claude mcp add airlock -- "${o.cli}" mcp`} />
        <p>Any other MCP client:</p>
        <Copy text={JSON.stringify(config, null, 2)} />
      </section>
      <Passphrase o={o} refresh={refresh} />
      <Browser o={o} refresh={refresh} />
      <UpdatesCard u={o.update} refresh={refresh} />
    </>
  );
}
