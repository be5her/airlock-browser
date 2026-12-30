/** What the page for a new task works out by itself. */
import type { Account, Attached, Choice, Guard, Head, Order, Providers } from "./api";
import { hostOf } from "./text";

/** A task as far as it is written. */
export interface Draft {
  text: string;
  account: string | null;
  copy: boolean;
  guard: Guard;
  /** The usual one, if none was chosen. */
  model: Choice | null;
  url: string;
  files: Attached[];
}

export const EMPTY: Draft = { text: "", account: null, copy: false, guard: "sensitive", model: null, url: "", files: [] };

export const draftOf = (o: Order): Draft => ({
  text: o.text,
  account: o.account,
  copy: o.copy,
  guard: o.guard,
  model: o.model,
  url: o.url ?? "",
  files: o.files.map((path) => ({ path, name: path.split(/[\\/]/).at(-1) ?? path, size: 0 })),
});

/** The model that a task gets: the chosen one if it is still there, or the usual one. */
export function modelOf(p: Providers | null, wish: Choice | null): { choice: Choice; name: string; provider: string } | null {
  const find = (c: Choice | null) => {
    const provider = c && p?.list.find((x) => x.id === c.provider);
    const model = provider && provider.models.find((m) => m.id === c.model);
    return model ? { choice: c, name: model.name, provider: provider.name } : null;
  };
  const first = p?.list.find((x) => x.models.length);
  return find(wish) ?? find(p?.model ?? null) ?? find(first ? { provider: first.id, model: first.models[0]!.id } : null);
}

/** What is being typed after an @, up to the cursor. */
export function mention(text: string, cursor: number): { from: number; word: string } | null {
  const m = /(?:^|\s)@([^\s@]*)$/.exec(text.slice(0, cursor));
  return m ? { from: cursor - m[1]!.length - 1, word: m[1]! } : null;
}

const has = (a: Account, word: string) => [a.alias, ...a.sites].some((s) => s.toLowerCase().includes(word.toLowerCase()));

export const matching = (accounts: Account[], word: string) => accounts.filter((a) => has(a, word));

/** Words that are the names of many accounts, but mostly mean something else. */
const PLAIN = new Set(["mail", "shop", "bank", "work", "office", "admin", "private", "account", "login", "test", "team", "books", "home", "cloud"]);

/** The account whose name or site is in the text, if it is only one. */
export function suggest(text: string, accounts: Account[]): { account: Account; word: string } | null {
  const words = new Set(text.toLowerCase().match(/[\p{L}\p{N}][\p{L}\p{N}.-]*[\p{L}\p{N}]/gu) ?? []);
  const found = accounts.flatMap((account) => {
    const names = [account.alias, ...account.sites.flatMap((s) => [s, s.replace(/^www\./, "").split(".")[0]!]), ...account.alias.split(/[\s_-]+/)];
    const word = names.map((n) => n.toLowerCase()).find((n) => n.length > 3 && !PLAIN.has(n) && words.has(n));
    return word ? [{ account, word }] : [];
  });
  if (found.length !== 1) return null;
  const { account, word } = found[0]!;
  // As the user has written it.
  const at = text.toLowerCase().indexOf(word);
  return { account, word: text.slice(at, at + word.length) };
}

/** An address the way people type it, or `null` if it is none. */
export function address(typed: string): string | null {
  const text = typed.trim();
  const full = /^[a-z][a-z0-9+.-]*:\/\//i.test(text) ? text : `https://${text}`;
  try {
    const u = new URL(full);
    return /^https?:$/.test(u.protocol) && u.hostname && !/\s/.test(text) ? u.href : null;
  } catch {
    return null;
  }
}

/** Tasks that were done before, the most frequent first and each of them once. */
export function again(heads: Head[]): { head: Head; times: number }[] {
  const all = new Map<string, { head: Head; times: number }>();
  // The latest of them counts, and they come first.
  for (const head of heads) {
    const key = `${head.name.toLowerCase()}\n${head.order.account}`;
    const had = all.get(key);
    if (had) had.times++;
    else all.set(key, { head, times: 1 });
  }
  return [...all.values()].sort((a, b) => b.times - a.times || b.head.changed - a.head.changed);
}

export const orderOf = (d: Draft, model: Choice): Order => ({
  text: d.text.trim(),
  account: d.account,
  copy: d.copy,
  guard: d.guard,
  model,
  url: d.url.trim() ? address(d.url) : null,
  files: d.files.map((f) => f.path),
});

export const siteOf = (a: Account) => hostOf(a.home);
