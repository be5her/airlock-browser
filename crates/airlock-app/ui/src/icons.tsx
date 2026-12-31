import { mark } from "./runs";

/** Icons, drawn on 20 by 20. */
const PATHS = {
  plus: "M10 4v12M4 10h12",
  ask: "M10 2.2l7.8 7.8-7.8 7.8L2.2 10zM10 6.6v4M10 13v.3",
  hand: "M5 3l10.5 7-4.6 1.2 2.7 4.9-2.3 1.2-2.7-5L5 15.6z",
  agent: "M10 3a7 7 0 107 7M10 8.2a1.8 1.8 0 100 3.6 1.8 1.8 0 000-3.6",
  key: "M7 3.6a3.4 3.4 0 100 6.8 3.4 3.4 0 000-6.8M9.6 9.6l6.9 6.9M13.4 13.4l2-2",
  hist: "M10 2.7a7.3 7.3 0 100 14.6 7.3 7.3 0 000-14.6M10 5.8V10l3 2",
  set: "M3 6h5M12 6h5M3 14h2M9 14h8M8 4h4v4H8zM5 12h4v4H5z",
  start: "M2.8 4h14.4v12H2.8zM6 7.6L8.6 10 6 12.4M10.6 12.6h3.4",
  lock: "M4.8 9h10.4v8H4.8zM7 9V6.4a3 3 0 016 0V9",
  pay: "M2.5 4.8h15v10.4h-15zM2.5 8.4h15M5.2 12h3",
  del: "M4 6h12M8 6V3.6h4V6M5.4 6l.9 11h7.4l.9-11M8.6 9v5M11.4 9v5",
  send: "M3 9.8L17 3.4 13 17l-3.2-5.2zM9.8 11.8L17 3.4",
  shield: "M10 2.4l6.6 2.3v4.6c0 4.1-2.8 6.8-6.6 8.2-3.8-1.4-6.6-4.1-6.6-8.2V4.7z",
  grant: "M7.4 3.6a2.9 2.9 0 100 5.8 2.9 2.9 0 000-5.8M2 16.4c0-3 2.2-4.9 5.4-4.9s5.4 1.9 5.4 4.9M15.4 6.5v6M12.4 9.5h6",
  out: "M8 3H3.8v14H8M8 10h9M13.8 6.4L17.4 10l-3.6 3.6",
  edit: "M4 16l1-4 8.5-8.5 3 3L8 15zM11.6 5.4l3 3",
  up: "M10 13V3.6M6 7.4l4-4 4 4M3.5 12.4v4.4h13v-4.4",
  down: "M10 3.4V13M6 9.2l4 4 4-4M3.5 16.8h13",
  help: "M10 2.5a7.5 7.5 0 100 15 7.5 7.5 0 000-15M7.7 8a2.4 2.4 0 114 1.9c-1 .7-1.7 1.1-1.7 2.1M10 14.2v.3",
  ok: "M4 10.6l4 4 8.2-9.2",
  x: "M5 5l10 10M15 5L5 15",
  back: "M12.5 4l-6 6 6 6",
  fwd: "M7.5 4l6 6-6 6",
  rel: "M16 10a6 6 0 11-1.8-4.3M16.2 2.8v3.6h-3.6",
  find: "M8.7 3.6a5.1 5.1 0 100 10.2 5.1 5.1 0 000-10.2M12.6 12.6l4.2 4.2",
  chev: "M5.4 7.8L10 12.4l4.6-4.6",
  eye: "M1.8 10S4.8 4.6 10 4.6 18.2 10 18.2 10 15.2 15.4 10 15.4 1.8 10 1.8 10M10 7.8a2.2 2.2 0 100 4.4 2.2 2.2 0 000-4.4",
  pause: "M7 4.4v11.2M13 4.4v11.2",
  stop: "M5 5h10v10H5z",
  play: "M6 4l10 6-10 6z",
  clip: "M14.6 9.4L9 15a3.2 3.2 0 01-4.6-4.6l6.3-6.3a2.2 2.2 0 013.1 3.1l-6 6",
  file: "M5 2.6h6.4L15.4 6.6v10.8H5zM11.2 2.8v4h4",
  ext: "M8 4H4v12h12v-4M11.5 4H16v4.5M16 4l-7 7",
  copy: "M7.4 7.4h9v9.2h-9zM4 13V3.4h9",
  more: "M4 9.3h1.4v1.4H4zM9.3 9.3h1.4v1.4H9.3zM14.6 9.3H16v1.4h-1.4z",
  globe: "M10 2.6a7.4 7.4 0 100 14.8 7.4 7.4 0 000-14.8M2.8 10h14.4M10 2.6c-5 4.6-5 10.2 0 14.8M10 2.6c5 4.6 5 10.2 0 14.8",
  warn: "M10 3l7.8 13.8H2.2zM10 8v4M10 14.2v.2",
  bar: "M10 2.6a7.4 7.4 0 100 14.8 7.4 7.4 0 000-14.8M4.8 4.8l10.4 10.4",
  chip: "M5.6 5.6h8.8v8.8H5.6zM8 2.6v3M12 2.6v3M8 14.4v3M12 14.4v3M2.6 8h3M2.6 12h3M14.4 8h3M14.4 12h3",
  again: "M4 10a6 6 0 101.8-4.3M3.8 2.8v3.6h3.6",
  pic: "M2.8 4h14.4v12H2.8zM4 14l4-4 3 3 2-2 3 3",
  text: "M4 5h12M4 10h12M4 15h7",
  plug: "M7 3v4M13 3v4M5 7h10v3a5 5 0 01-10 0zM10 15v3",
} as const;

export type IconName = keyof typeof PATHS;

export const Icon = ({ name, full }: { name: IconName; full?: boolean }) => (
  <svg className={`i i-${name}${full ? " f" : ""}`} viewBox="0 0 20 20" aria-hidden="true"><path d={PATHS[name]} /></svg>
);

/** The door, half open. */
export const Logo = () => (
  <svg className="logo" viewBox="0 0 24 24" aria-hidden="true">
    <rect x="1" y="1" width="22" height="22" rx="3" fill="currentColor" />
    <path d="M12 5.5a6.5 6.5 0 010 13z" fill="var(--hull)" />
    <path d="M12 5.5a6.5 6.5 0 000 13" fill="none" stroke="var(--hull)" strokeWidth="1.8" />
  </svg>
);

/** What a session is doing, as its ring shows it. */
export type RunState = "work" | "ask" | "you" | "idle" | "end" | "err";

const RINGS: Record<RunState, React.ReactNode> = {
  work: (
    <>
      <circle cx="23" cy="23" r="21" stroke="var(--hull-2)" strokeWidth="3" />
      <circle className="spin" cx="23" cy="23" r="21" stroke="var(--go)" strokeWidth="4" strokeDasharray="44 88" />
    </>
  ),
  ask: (
    <>
      <circle cx="23" cy="23" r="21" stroke="#1B1600" strokeWidth="4" />
      <circle cx="23" cy="23" r="21" stroke="#FFC31F" strokeWidth="4" strokeDasharray="9 5" />
    </>
  ),
  you: <circle cx="23" cy="23" r="20.5" stroke="var(--you)" strokeWidth="5" />,
  idle: <circle cx="23" cy="23" r="21" stroke="var(--ink-2)" strokeWidth="1.6" strokeDasharray="2 4" />,
  end: <circle cx="23" cy="23" r="21" stroke="var(--ink)" strokeWidth="1.6" />,
  err: <circle cx="23" cy="23" r="21" stroke="var(--stop)" strokeWidth="3" strokeDasharray="14 5" />,
};

const BADGES: Partial<Record<RunState, React.ReactNode>> = {
  ask: (
    <>
      <path d="M10 .8L19.2 10 10 19.2.8 10z" fill="#FFC31F" stroke="#1B1600" strokeWidth="1.4" />
      <path d="M10 5.4v5.4M10 13.4v1.2" stroke="#1B1600" strokeWidth="2.2" />
    </>
  ),
  you: (
    <>
      <rect x="1" y="1" width="18" height="18" rx="3" fill="#2347D6" stroke="#fff" strokeWidth="1.4" />
      <path d="M6.4 4.6l7.6 5.2-3.4.9 1.9 3.6-1.7.9-1.9-3.7-2.5 2.3z" fill="#fff" />
    </>
  ),
  end: (
    <>
      <rect x="2" y="2" width="16" height="16" rx="2" fill="var(--ink)" />
      <path d="M5.6 10.4l3 3 5.6-6.4" stroke="var(--deck)" strokeWidth="2.2" fill="none" />
    </>
  ),
  err: (
    <>
      <rect x="2" y="2" width="16" height="16" rx="2" fill="#B52A18" stroke="#fff" strokeWidth="1.2" />
      <path d="M10 5.4v5.4M10 13v1.4" stroke="#fff" strokeWidth="2.2" />
    </>
  ),
};

/** Two letters and a colour for a site, always the same ones. */
export const Porthole = ({ of, state }: { of: string; state: RunState }) => {
  const [letters, colour] = mark(of);
  return (
    <span className="ph" aria-hidden="true">
      <svg viewBox="0 0 46 46">{RINGS[state]}</svg>
      <b style={{ background: colour }}>{letters}</b>
      {BADGES[state] && <span className="bd"><svg viewBox="0 0 20 20">{BADGES[state]}</svg></span>}
    </span>
  );
};

export const Disc = ({ of }: { of: string }) => {
  const [letters, colour] = mark(of);
  return <span className="disc" style={{ background: colour }} aria-hidden="true">{letters}</span>;
};

/** An AI provider fails: hollow while every task goes on, full once one has stopped. */
export const Triangle = ({ full }: { full: boolean }) => (
  <svg className="tri" viewBox="0 0 22 20" aria-hidden="true">
    <path d="M11 1.6L21 18.6H1z" fill={full ? "#B52A18" : "var(--plate)"} stroke={full ? "#fff" : "var(--stop-ink)"} strokeWidth="1.8" strokeLinejoin="round" />
    <path d="M11 7.2v5.2M11 14.2v2" stroke={full ? "#fff" : "var(--stop-ink)"} strokeWidth="2.1" />
  </svg>
);
