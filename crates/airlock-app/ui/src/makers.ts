/** What the settings work out about AI providers. */
import type { Offered, Provider, Trouble, Wire } from "./api";
import { locale, t, type Text } from "./i18n";

export interface Maker {
  wire: Wire;
  name: string;
  letters: string;
  about: Text;
  /** How its keys look. */
  key: string;
}

/** Those that Airlock knows the address of. */
export const MAKERS: Maker[] = [
  { wire: "anthropic", name: "Anthropic", letters: "An", about: "Claude models", key: "sk-ant-…" },
  { wire: "responses", name: "OpenAI", letters: "Oa", about: "GPT models", key: "sk-…" },
  { wire: "interactions", name: "Google", letters: "Go", about: "Gemini models", key: "" },
];

/** What other servers can speak, the most common first. */
export const PROTOCOLS: [Wire, Text][] = [
  ["chat", "OpenAI, Chat Completions (most servers)"],
  ["responses", "OpenAI, Responses"],
  ["anthropic", "Anthropic, Messages"],
  ["interactions", "Google, Interactions"],
];

export const lettersOf = (p: Provider) =>
  (p.maker && MAKERS.find((m) => m.wire === p.wire)?.letters) || [...p.name.replace(/[^\p{L}\p{N}]/gu, "")].slice(0, 2).join("") || "AI";

/** The newest model at each price, but not many: a list to choose from has to stay short. */
export function suggested(offered: Offered[]): string[] {
  const seen = new Set<number>();
  const some = offered.filter((m) => {
    const price = m.price?.[1];
    if (price === undefined || seen.has(price)) return false;
    seen.add(price);
    return true;
  });
  return (some.length ? some.slice(0, 4) : offered.slice(0, offered.length > 5 ? 1 : 5)).map((m) => m.id);
}

/** The one in the middle by price: good for most tasks, and nobody is surprised by the bill. */
export function usual(offered: Offered[], chosen: string[]): string | null {
  const some = offered.filter((m) => chosen.includes(m.id));
  const priced = some.filter((m) => m.price).sort((a, b) => a.price![1] - b.price![1]);
  return (priced[Math.floor((priced.length - 1) / 2)] ?? some[0])?.id ?? null;
}

const dollars = (n: number) => `$${n < 1 && n > 0 ? n.toFixed(2) : Number(n.toFixed(2))}`;

export const priceOf = (m: Offered) =>
  m.price && t("{read} in, {written} out for a million tokens", { read: dollars(m.price[0]), written: dollars(m.price[1]) });

/** What this month has cost so far. */
export function spentOf(p: Provider, now: number): string {
  const d = new Date(now);
  const month = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}`;
  if (p.spent?.month !== month) return t("Not used this month");
  const { usd, tokens } = p.spent;
  if (usd > 0) return usd < 0.01 ? t("This month less than $0.01") : t("This month about {money}", { money: `$${usd.toFixed(2)}` });
  return t("This month {tokens} tokens", { tokens: tokens.toLocaleString(locale()) });
}

export const isTrouble = (e: unknown): e is Trouble => typeof e === "object" && e !== null && "kind" in e;
