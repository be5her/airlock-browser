import { type FormEvent, type ReactNode, useState } from "react";
import { api } from "./api";
import { Icon } from "./icons";
import { plain } from "./text";
import { Btn, Dialog, Link, Secret, useTask } from "./ui";
import { appSays, t } from "./i18n";

/** Instead of whatever needs the passphrase. */
export function Locked({ refresh, look }: {
  refresh: () => void;
  /** Leads to what works without it, unless that is what is on the screen. */
  look?: () => void;
}) {
  const [passphrase, setPassphrase] = useState("");
  const [help, setHelp] = useState(false);
  const task = useTask(refresh);
  const unlock = async (e: FormEvent) => {
    e.preventDefault();
    if (!passphrase || task.busy) return;
    if (await task.run(() => api.unlock(passphrase))) setPassphrase("");
  };
  const say = (e: string): ReactNode => (/not the vault's passphrase/i.test(e) ? t("That passphrase is not right. Try again.") : appSays(plain(e)));
  return (
    <div className="locked">
      <form className="hatch" onSubmit={unlock}>
        <span className="ic-b"><Icon name="lock" /></span>
        <h1 className="h2">{t("Airlock is locked")}</h1>
        <p className="m2">{t("Accounts, conversations and history open with your passphrase.")}</p>
        <div className={task.error ? "fld bad" : "fld"}>
          <Secret label={t("Passphrase")} placeholder={t("Passphrase")} autoFocus value={passphrase} set={setPassphrase} />
          {task.error && <span className="errt" role="alert"><Icon name="warn" />{say(task.error)}</span>}
        </div>
        <Btn kind={passphrase && !task.busy ? "pri lg" : "off lg"} type="submit" disabled={!passphrase || task.busy}>{task.busy ? t("Unlocking…") : t("Unlock")}</Btn>
      </form>
      <p className="s">{t("Forgotten? Nobody can recover it.")} <Link onClick={() => setHelp(true)}>{t("What you can still do")}</Link></p>
      {help && (
        <Dialog close={() => setHelp(false)}>
          <h2 className="h2">{t("Without the passphrase")}</h2>
          <p>{t("Agents from outside can still browse without an account. You can watch them and answer their questions, and most settings work.")}</p>
          <p className="m2">{t("Accounts, API keys, conversations and history stay closed. If the passphrase is lost, they have to be set up again.")}</p>
          <div className="row end">
            <Btn onClick={() => setHelp(false)}>{t("Close")}</Btn>
            {look && <Btn kind="pri" onClick={look}>{t("Go on without it")}</Btn>}
          </div>
        </Dialog>
      )}
    </div>
  );
}
