import { getCurrentWindow } from "@tauri-apps/api/window";
import type { ReactNode } from "react";
import { Logo } from "./icons";
import { t } from "./i18n";

/** macOS draws its own buttons on top of the title bar. */
export const MAC = /Mac/.test(navigator.userAgent);

const own = (f: (w: ReturnType<typeof getCurrentWindow>) => Promise<void>) => () => void f(getCurrentWindow()).catch(console.error);

/** The title bar, which Airlock draws itself. The window can be moved with it. */
export function TitleBar({ children, name = "Airlock", asks, close }: {
  children?: ReactNode;
  name?: string;
  /** The window asks something. */
  asks?: boolean;
  /** For a window that can only be closed. */
  close?: string;
}) {
  return (
    <header className={`tb ${asks ? "asks" : ""} ${MAC ? "mac" : ""}`} data-tauri-drag-region>
      <Logo />
      <span data-tauri-drag-region>{name}</span>
      <div className="mid" data-tauri-drag-region>{children}</div>
      {!MAC && (
        <div className="wc">
          {!close && (
            <>
              <button type="button" tabIndex={-1} aria-label={t("Minimize")} onClick={own((w) => w.minimize())}>
                <svg viewBox="0 0 11 11"><path d="M0 6h11" /></svg>
              </button>
              <button type="button" tabIndex={-1} aria-label={t("Maximize")} onClick={own((w) => w.toggleMaximize())}>
                <svg viewBox="0 0 11 11"><path d="M.6.6h9.8v9.8H.6z" /></svg>
              </button>
            </>
          )}
          <button type="button" tabIndex={-1} className="x" aria-label={close ?? t("Close")} title={close} onClick={own((w) => w.close())}>
            <svg viewBox="0 0 11 11"><path d="M0 0l11 11M11 0L0 11" /></svg>
          </button>
        </div>
      )}
    </header>
  );
}
