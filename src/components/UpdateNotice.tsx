import { Sparkles, X } from "lucide-react";
import { t } from "../i18n";
import { AppUpdate } from "../hooks/useAppUpdate";

export function UpdateNotice({ update }: { update: AppUpdate }) {
  const latest = update.info?.latest;
  if (!latest || update.dismissed) return null;

  return (
    <div className="tools-notice tone-accent">
      <Sparkles />
      <div role="status">
        <b>{t("update.availableTitle", { version: latest })}</b>
        <p>{t("update.available", { version: latest })}</p>
      </div>
      <button type="button" className="button primary" onClick={update.openRelease}>
        {t("update.download")}
      </button>
      <button
        type="button"
        className="icon-button"
        aria-label={t("action.notNow")}
        title={t("action.notNow")}
        onClick={update.dismiss}
      >
        <X />
      </button>
    </div>
  );
}
