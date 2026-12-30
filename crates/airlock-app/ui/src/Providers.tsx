import { type FormEvent, useEffect, useRef, useState } from "react";
import { api, type Choice, type Model, type Offered, type Provider, type Providers as All, type Status, type Trouble, type Typed, type Wire } from "./api";
import type { Go } from "./go";
import { Icon } from "./icons";
import { isTrouble, lettersOf, type Maker, MAKERS, priceOf, PROTOCOLS, spentOf, suggested, usual } from "./makers";
import { TROUBLES } from "./runs";
import { count, plain } from "./text";
import { Band, Btn, Field, Glass, Link, More, Outcome, Pick, Search, Secret, Tag, useAsking, useTask } from "./ui";

/** What is being entered: a new provider, or a change of one. */
type Form = { maker: Maker | null; old: Provider | null };

const Badge = ({ letters }: { letters: string }) => <span className="badge" aria-hidden="true">{letters}</span>;

const Said = ({ name, t }: { name: string; t: Trouble }) =>
  t.said ? (
    <Glass who={`${name} answered`} icon="plug"><p className="mono s said">{t.status !== null && `${t.status}: `}{plain(t.said)}</p></Glass>
  ) : null;

function Connect({ form, all, close, saved }: { form: Form; all: All; close: () => void; saved: () => void }) {
  const { maker, old } = form;
  const own = maker === null;
  const [name, setName] = useState(old?.name ?? maker?.name ?? "");
  const [wire, setWire] = useState<Wire>(old?.wire ?? maker?.wire ?? "chat");
  const [url, setUrl] = useState(own ? (old?.url ?? "") : "");
  const [key, setKey] = useState("");
  const [offered, setOffered] = useState<Offered[] | null>(null);
  const [trouble, setTrouble] = useState<Trouble | null>(null);
  const [testing, setTesting] = useState(false);
  const [chosen, setChosen] = useState<string[]>(old?.models.map((m) => m.id) ?? []);
  const isUsual = all.model?.provider === old?.id && old ? all.model!.model : null;
  const [first, setFirst] = useState<string | null>(isUsual);
  const [find, setFind] = useState("");
  const [more, setMore] = useState("");
  const task = useTask();
  /** Counts the tests, since only the answer to the latest one matters. */
  const turn = useRef(0);
  const none = !all.list.some((p) => p.id !== old?.id && p.models.length);
  const title = plain(name) || "The server";
  const typed = (): Typed => ({ id: old?.id ?? "", wire, url: url.trim(), key: key.trim() || null });
  const canTest = own ? url.trim() !== "" : key.trim() !== "" || old !== null;

  const test = async () => {
    const mine = ++turn.current;
    setTesting(true);
    setTrouble(null);
    try {
      const got = await api.testProvider(typed());
      if (mine !== turn.current) return;
      setOffered(got);
      // What was chosen before stays, as far as it is still there.
      const ids = new Set(got.map((m) => m.id));
      const now = chosen.filter((id) => ids.has(id));
      const wish = now.length ? now : suggested(got);
      setChosen(wish);
      if (first === null || !wish.includes(first)) setFirst(none || first !== null ? usual(got, wish) : null);
    } catch (e) {
      if (mine !== turn.current) return;
      setOffered(null);
      setTrouble(isTrouble(e) ? e : { kind: "odd", status: null, said: String(e), after: null });
    } finally {
      if (mine === turn.current) setTesting(false);
    }
  };
  // Its models are of use at once, and they show whether it still works.
  const begin = useRef(old ? test : null);
  useEffect(() => void begin.current?.(), []);
  /** Whatever was found out belongs to the earlier address or key. */
  const forget = () => {
    turn.current++;
    setTesting(false);
    setOffered(null);
    setTrouble(null);
  };

  const list: Offered[] = offered ?? old?.models.map((m) => ({ ...m, price: null })) ?? [];
  const extra = chosen.filter((id) => !list.some((m) => m.id === id));
  const known = (id: string): Model => list.find((m) => m.id === id) ?? { id, name: id, window: null, output: null, sees: null };
  const seen = list.filter((m) => `${m.id} ${m.name}`.toLowerCase().includes(find.trim().toLowerCase()));
  const toggle = (id: string) => {
    const now = chosen.includes(id) ? chosen.filter((x) => x !== id) : [...chosen, id];
    setChosen(now);
    if (first === id && !now.includes(id)) setFirst(none ? usual(list, now) : null);
    else if (none && first === null) setFirst(now[0] ?? null);
  };
  const working = offered !== null || (old !== null && key === "" && url === (own ? old.url : ""));
  const ready = chosen.length > 0 && name.trim() !== "" && !task.busy && !testing && (working || (own && trouble?.kind === "odd"));
  const save = (e: FormEvent) => {
    e.preventDefault();
    if (!ready) return void (canTest && !offered && test());
    void task.run(async () => {
      const id = await api.saveProvider(typed(), name, chosen.map((c) => {
        const { id, name, window, output, sees } = known(c);
        return { id, name, window, output, sees };
      }));
      if (first) await api.chooseModels({ provider: id, model: first }, all.fallback);
    }).then((ok) => ok && saved());
  };
  return (
    <form className="col gap18 connect" onSubmit={save}>
      <div className="row head">
        <div className="grow">
          <h1 className="h1">{old ? `Change ${plain(old.name)}` : maker ? `Connect ${maker.name}` : "Connect another address"}</h1>
          <p className="m2">
            {maker ? `Make a key on the website of ${maker.name}, then paste it here.` : "Any server that speaks one of these protocols, also one in your own network."}
          </p>
        </div>
        {maker && <Btn icon="ext" onClick={() => void task.run(() => api.openProviderPage(maker.wire, "keys"))}>Open its website</Btn>}
      </div>
      <Outcome of={task} />
      {own && (
        <>
          <Field name="Name"><span className="in"><input autoFocus={!old} required value={name} placeholder="Studio server" onChange={(e) => setName(e.target.value)} /></span></Field>
          <Field name="Address" about="The part before the name of the function, for example with /v1 at the end.">
            <span className="in mono"><input required dir="ltr" spellCheck={false} value={url} placeholder="http://10.0.4.20:8080/v1" onChange={(e) => { setUrl(e.target.value); forget(); }} /></span>
          </Field>
          <div className="fld">
            <span>Compatible with</span>
            <Pick label="Compatible with" value={wire} set={(v) => { setWire(v as Wire); forget(); }}>
              {PROTOCOLS.map(([w, text]) => <option key={w} value={w}>{text}</option>)}
            </Pick>
          </div>
        </>
      )}
      <Field
        name="API key" optional={own}
        about={old && old.keyEnd !== null ? `The stored one${old.keyEnd && ` ends in ${old.keyEnd}`} stays if you leave this empty.` : "It is kept like your logins: encrypted on this computer, shown to no agent and to no website."}
      >
        <Secret value={key} set={(v) => { setKey(v); forget(); }} autoFocus={!own && !old} placeholder={maker?.key} />
      </Field>
      {trouble ? (
        <>
          <Band kind="no" icon="warn" alert actions={<Btn kind="sm" disabled={testing} onClick={() => void test()}>Test again</Btn>}>
            <b>This does not work yet.</b> {title} {TROUBLES[trouble.kind].about}
          </Band>
          <Said name={title} t={trouble} />
        </>
      ) : offered ? (
        <Band kind="ok" icon="ok" actions={<Btn kind="sm" disabled={testing} onClick={() => void test()}>Test again</Btn>}>
          <b>{key || (old && old.keyEnd !== null) ? "The key works." : "It answers."}</b> {title} offers {count(offered.length, "model")}.
        </Band>
      ) : (
        <div className="row">
          <Btn kind={canTest && !testing ? (old ? "" : "pri") : "off"} icon="ok" type="submit" disabled={!canTest || testing}>
            {testing ? "Asks the provider…" : "Test the key"}
          </Btn>
          <span className="s m2">This asks for the list of models and costs nothing.</span>
        </div>
      )}
      {(list.length > 0 || (own && trouble)) && (
        <div className="col gap7">
          <div className="row"><h2 className="h3 grow">Models you want to choose from</h2>{list.length > 8 && <Search label="Find a model" value={find} set={setFind} />}</div>
          <div className="plate models">
            {[...seen, ...extra.map((id) => ({ ...known(id), price: null }))].map((m) => {
              const on = chosen.includes(m.id);
              return (
                <div className="srow" key={m.id}>
                  <label>
                    <input type="checkbox" className="cb" checked={on} onChange={() => toggle(m.id)} />
                    <span><b>{plain(m.name)}</b>{m.name !== m.id && <small className="mono">{m.id}</small>}</span>
                  </label>
                  {m.price && <small className="s m2">{priceOf(m)}</small>}
                  {on && (first === m.id ? <Tag kind="ok" icon="ok">Default for new tasks</Tag> : <Link onClick={() => setFirst(m.id)}>Make default</Link>)}
                </div>
              );
            })}
            {own && (
              <div className="srow">
                <span className="in grow">
                  <input
                    aria-label="Name of another model" placeholder="Name of another model" spellCheck={false} value={more}
                    onChange={(e) => setMore(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key !== "Enter" || !more.trim()) return;
                      e.preventDefault();
                      if (!chosen.includes(more.trim())) toggle(more.trim());
                      setMore("");
                    }}
                  />
                </span>
                <Btn kind="sm" icon="plus" disabled={!more.trim()} onClick={() => { if (!chosen.includes(more.trim())) toggle(more.trim()); setMore(""); }}>Add</Btn>
              </div>
            )}
          </div>
        </div>
      )}
      <Band icon="up">
        <b>What leaves this computer:</b> your messages, and the text and pictures of the pages an agent looks at, go to {plain(name) || "the server"}. Passwords, cookies and keys do not.
      </Band>
      <div className="row">
        <Btn kind={ready ? "pri lg" : "off lg"} icon="lock" type="submit" disabled={!ready}>Save</Btn>
        <Btn kind="qt lg" onClick={close}>Cancel</Btn>
      </div>
    </form>
  );
}

function Card({ p, trouble, waits, test, change, remove, go, billing }: {
  p: Provider;
  trouble: Trouble | undefined;
  /** Tasks that have stopped because of it. */
  waits: Status[];
  test: () => Promise<void>;
  change: () => void;
  remove: () => void;
  go: Go;
  billing: () => void;
}) {
  const [testing, setTesting] = useState(false);
  const [fine, setFine] = useState(false);
  const about = [
    count(p.models.length, "model"),
    p.keyEnd ? `key ends in ${p.keyEnd}` : p.keyEnd === null ? "no key" : "key stored",
    !p.maker && plain(p.url),
  ].filter(Boolean).join(", ");
  const run = () => {
    setTesting(true);
    setFine(false);
    void test().then(() => setFine(true), () => {}).finally(() => setTesting(false));
  };
  const soft = trouble && ["limit", "overloaded", "unreachable"].includes(trouble.kind);
  const state = !trouble ? <Tag kind="ok" icon="ok">{fine ? "Works" : "Connected"}</Tag> : (
    <Tag kind={soft ? "warn" : "no"} icon={trouble.kind === "no-credit" ? "pay" : trouble.kind === "limit" ? "hist" : trouble.kind === "key-refused" ? "x" : "warn"}>
      {TROUBLES[trouble.kind].short.replace(/^./, (c) => c.toUpperCase())}
    </Tag>
  );
  return (
    <div className="plate prov-card">
      <div className="row pad">
        <Badge letters={lettersOf(p)} />
        <div className="grow">
          <div className="row wrap"><h2 className="h3">{plain(p.name)}</h2>{state}</div>
          <small className="s m2">{about}. {spentOf(p, Date.now())}.</small>
        </div>
        <Btn kind="sm" disabled={testing} onClick={run}>{testing ? "Testing…" : "Test"}</Btn>
        <Btn kind="sm" onClick={change}>Change</Btn>
        <More items={[{ icon: "del", name: "Remove…", danger: true, run: remove }]} />
      </div>
      {trouble && (
        <Band
          kind={soft ? "warn flat" : "no flat"}
          icon={soft ? "hist" : "warn"}
          actions={
            <>
              {trouble.kind === "key-refused" && <Btn kind="sm" icon="key" onClick={change}>Enter a new key</Btn>}
              {trouble.kind === "no-credit" && p.maker && <Btn kind="sm" icon="ext" onClick={billing}>Add credit</Btn>}
              {waits[0] && <Btn kind="sm" onClick={() => go.run(`t:${waits[0]!.id}`)}>See {waits.length > 1 ? "a" : "the"} stopped task</Btn>}
            </>
          }
        >
          <b>{plain(p.name)} {TROUBLES[trouble.kind].about}</b>
          {waits.length > 0 && ` ${count(waits.length, "task waits", "tasks wait")} for it.`}
        </Band>
      )}
    </div>
  );
}

const join = (c: Choice | null) => (c ? `${c.provider}\n${c.model}` : "");
const split = (v: string): Choice | null => {
  const [provider, model] = v.split("\n");
  return provider && model ? { provider, model } : null;
};

export function AiProviders({ all, troubles, tasks, refresh, go, clients }: {
  all: All;
  troubles: { [provider: string]: Trouble };
  tasks: Status[];
  refresh: () => void;
  go: Go;
  clients: number;
}) {
  const [form, setForm] = useState<Form | null>(null);
  const [adding, setAdding] = useState(false);
  const task = useTask(refresh);
  const [asking, ask] = useAsking();
  if (form)
    return (
      <Connect
        key={form.old?.id ?? form.maker?.wire ?? "own"}
        form={form}
        all={all}
        close={() => setForm(null)}
        saved={() => {
          setForm(null);
          setAdding(false);
          refresh();
        }}
      />
    );
  const { list } = all;
  const bad = list.filter((p) => troubles[p.id]).length;
  const waits = (p: Provider) => tasks.filter((t) => t.state.is === "stopped" && t.state.halt.why === "provider" && t.state.halt.provider === p.id);
  const remove = (p: Provider) => ask({
    title: `Remove ${plain(p.name)}?`,
    about: <p>Airlock deletes the key from this computer. Tasks that use it stop, and you can go on with them with another model. The key itself stays valid until you delete it at the provider.</p>,
    yes: "Remove it", no: "Keep it", icon: "del",
    onYes: () => void task.run(() => api.removeProvider(p.id)),
  });
  const makers = (
    <div className="makers">
      {MAKERS.map((m) => (
        <div key={m.wire} className="plate row pad">
          <Badge letters={m.letters} />
          <div className="grow"><h2 className="h3">{m.name}</h2><small className="s m2">{m.about}</small></div>
          <Btn aria-label={`Connect ${m.name}`} onClick={() => setForm({ maker: m, old: null })}>Connect</Btn>
        </div>
      ))}
      <div className="plate row pad">
        <Badge letters="+" />
        <div className="grow"><h2 className="h3">Another address</h2><small className="s m2">Any server compatible with one of these, also in your own network</small></div>
        <Btn aria-label="Connect another address" onClick={() => setForm({ maker: null, old: null })}>Connect</Btn>
      </div>
    </div>
  );
  if (!list.length || adding)
    return (
      <div className="col gap18">
        <div>
          <h1 className="h1">{list.length ? "Connect another provider" : "AI providers"}</h1>
          <p className="m2">The AI does the thinking, Airlock does the browsing. Connect a provider with an API key to give tasks here. You pay the provider directly.</p>
        </div>
        <Outcome of={task} />
        {makers}
        <Band icon="lock"><b>The key is kept like your logins:</b> encrypted on this computer, shown to no agent and to no website.</Band>
        {list.length ? <div><Btn onClick={() => setAdding(false)}>Back</Btn></div> : (
          <p className="row m2 top0"><Icon name="plug" /><span>You use Claude Code or another agent? It needs no key here. <Link onClick={() => go.settings("outside")}>{clients ? "See how it is connected" : "Connect it instead"}</Link></span></p>
        )}
      </div>
    );
  const models = list.flatMap((p) => p.models.map((m) => ({ p, m })));
  const options = list.map((p) => (
    <optgroup key={p.id} label={plain(p.name)}>
      {p.models.map((m) => <option key={m.id} value={join({ provider: p.id, model: m.id })}>{plain(m.name)}</option>)}
    </optgroup>
  ));
  const there = (c: Choice | null) => (models.some((x) => x.p.id === c?.provider && x.m.id === c.model) ? join(c) : "");
  const usualNow = there(all.model) || (models[0] ? join({ provider: models[0].p.id, model: models[0].m.id }) : "");
  return (
    <div className="col gap18">
      <div className="row head">
        <div className="grow">
          <h1 className="h1">AI providers</h1>
          <p className="m2">{bad ? `${bad} of ${count(list.length, "provider needs", "providers need")} attention.` : "Your text and what the pages show go to the provider you choose for a task."}</p>
        </div>
        <Btn icon="plus" onClick={() => setAdding(true)}>Connect another</Btn>
      </div>
      <Outcome of={task} />
      {list.map((p) => (
        <Card
          key={p.id}
          p={p}
          trouble={troubles[p.id]}
          waits={waits(p)}
          go={go}
          test={async () => {
            // A maker's address is known. The stored key is used, which the window does not have.
            const ok = await task.run(async () => {
              await api.testProvider({ id: p.id, wire: p.wire, url: p.url, key: null }).catch((e) => {
                throw isTrouble(e) ? `${p.name} ${TROUBLES[e.kind].about}${e.said ? ` It said: ${e.said}` : ""}` : e;
              });
            });
            if (!ok) throw new Error("It failed, and that is shown");
          }}
          change={() => setForm({ maker: p.maker ? (MAKERS.find((m) => m.wire === p.wire) ?? null) : null, old: p })}
          remove={() => remove(p)}
          billing={() => void task.run(() => api.openProviderPage(p.wire, "billing"))}
        />
      ))}
      <div className="plate">
        <div className="srow">
          <div><b>Model for new tasks</b><small>You can choose another one for each task.</small></div>
          <Pick label="Model for new tasks" value={usualNow} set={(v) => void task.run(() => api.chooseModels(split(v), all.fallback))}>{options}</Pick>
        </div>
        <div className="srow">
          <div><b>If a provider fails, offer</b><small>Airlock never switches by itself, because the pages would go to another company.</small></div>
          <Pick label="If a provider fails, offer" value={there(all.fallback)} set={(v) => void task.run(() => api.chooseModels(split(usualNow), split(v)))}>
            <option value="">Nothing</option>
            {options}
          </Pick>
        </div>
      </div>
      <p className="row s m2 top0"><Icon name="lock" /><span>Keys are encrypted on this computer. Costs are estimates from the tokens used.</span></p>
      {asking}
    </div>
  );
}
