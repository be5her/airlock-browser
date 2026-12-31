import type { Go } from "./go";
import { Icon } from "./icons";
import { Btn } from "./ui";
import { rich, t } from "./i18n";

/** Shown while nothing is set up: what Airlock is for, and the two ways to begin. */
export const First = ({ go, skip }: { go: Go; skip: () => void }) => (
  <div className="main first">
    <section className="hull0">
      <h1>{t("Let AI act on the web. Keep the keys.")}</h1>
      <p>{t("Airlock is a browser for AI agents. They can work in your accounts, but your passwords stay here and serious steps wait for your yes.")}</p>
      <span className="sp" />
      <div className="sides">
        <div className="plate">
          <b>{t("Stays with you")}</b>
          <p><Icon name="lock" />{t("Passwords")}</p>
          <p><Icon name="lock" />{t("Cookies and tokens")}</p>
          <p><Icon name="lock" />{t("The last word")}</p>
        </div>
        <div className="gl">
          <b>{t("Agent sees")}</b>
          <p><Icon name="globe" />{t("The page")}</p>
          <p><Icon name="key" />{t("A name: my-shop")}</p>
          <p><Icon name="ask" />{t("Your answer")}</p>
        </div>
      </div>
    </section>
    <section className="col gap14 who0">
      <h2 className="h2">{t("Who should do the work?")}</h2>
      <div className="plate pad way strong">
        <span className="ic-b"><Icon name="chip" /></span>
        <div>
          <h3 className="h3">{t("Give tasks here in Airlock")}</h3>
          <p className="m2">{t("Connect an AI provider with an API key, for example Anthropic, OpenAI or Google.")}</p>
          <Btn kind="pri" onClick={() => { skip(); go.settings("ai"); }}>{t("Connect an AI")}</Btn>
        </div>
      </div>
      <div className="plate pad way">
        <span className="ic-b"><Icon name="plug" /></span>
        <div>
          <h3 className="h3">{t("Use an agent I already have")}</h3>
          <p className="m2">{t("Claude Code or any other MCP client. Copy one line and it can open sessions here.")}</p>
          <Btn onClick={() => { skip(); go.settings("outside"); }}>{t("Show me the line")}</Btn>
        </div>
      </div>
      <h3 className="h3">{t("After that")}</h3>
      <p className="row top0"><Icon name="key" /><span>{rich("<b>Add accounts</b> the agents may use. You can start without any.")}</span></p>
      <p className="row top0"><Icon name="lock" /><span>{rich("<b>Set a passphrase</b> if other people use this computer.")}</span></p>
      <span className="sp" />
      <div className="row"><Btn kind="qt" onClick={skip}>{t("Look around first")}</Btn><span className="sp" /><span className="s m2">{t("Your keys and logins stay on this computer.")}</span></div>
    </section>
  </div>
);
