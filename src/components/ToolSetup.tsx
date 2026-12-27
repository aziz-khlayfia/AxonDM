import { useEffect, useState } from "react";
import { CircleCheck, Download, TriangleAlert, X } from "lucide-react";
import { engineText, friendlyError } from "../errors";
import { bytes, list, percentage, t, wholeMegabytes } from "../i18n";
import { ToolSetup, ToolStatus } from "../models";
import { Tools } from "../hooks/useTools";

const isRunning = (setup?: ToolSetup) => !!setup && !setup.error;
const names = (tools: ToolStatus[]) =>
  list(tools.map((tool) => (tool.key === "deno" ? "Deno" : tool.name)));
const downloadSize = (tools: ToolStatus[]) => wholeMegabytes(tools.reduce((sum, tool) => sum + (tool.download_size ?? 0), 0));
/** The other tools are called by their own name in every language. */
const title = ({ name }: ToolStatus) =>
  name === "Browser capture" ? t("tools.capture") : name === "JavaScript runtime" ? t("tools.runtime") : name;

function progressOf(setup: ToolSetup) {
  if (setup.checking) return { text: t("tools.unpacking") };
  if (!setup.total) return { text: t("tools.starting") };
  const percent = Math.floor((setup.downloaded / setup.total) * 100);
  return { text: t("tools.progress", { percent: percentage(percent), total: bytes(setup.total) }), percent };
}

function SetupBar({ name, setup }: { name: string; setup: ToolSetup }) {
  const { percent } = progressOf(setup);
  return (
    <div className={`progress tone-accent ${percent === undefined ? "indeterminate" : ""}`} role="progressbar" aria-label={t("tools.settingUpOne", { name })} aria-valuenow={percent}>
      <i style={{ width: `${percent ?? 0}%` }} />
    </div>
  );
}

/** Offers the missing tools where they are needed. It disappears once everything is ready. */
export function ToolsNotice({ tools, onDismiss }: { tools: Tools; onDismiss?: () => void }) {
  const { missing, setups, install, cancel } = tools;
  if (!missing.length) return null;
  const running = missing.filter((tool) => isRunning(setups[tool.key!]));
  const failed = missing.find((tool) => setups[tool.key!]?.error);
  const idle = missing.filter((tool) => !running.includes(tool));
  const keys = (list: ToolStatus[]) => list.map((tool) => tool.key!);
  return (
    <div className={`tools-notice tone-${failed && !running.length ? "danger" : "accent"}`}>
      {failed && !running.length ? <TriangleAlert /> : <Download />}
      <div role="status">
        <b>{running.length ? t("tools.settingUp") : failed ? t("tools.failed", { name: names([failed]) }) : t("tools.offerTitle")}</b>
        {running.length ? (
          running.map((tool) => (
            <div key={tool.key} className="setup-line">
              <span>{names([tool])}</span>
              <SetupBar name={tool.name} setup={setups[tool.key!]} />
              <small>{progressOf(setups[tool.key!]).text}</small>
            </div>
          ))
        ) : (
          <p>{failed ? friendlyError(setups[failed.key!].error) : t("tools.offer", { names: names(missing), size: downloadSize(missing) })}</p>
        )}
      </div>
      {running.length ? (
        <button type="button" className="button" onClick={() => cancel(keys(running))}>{t("action.cancel")}</button>
      ) : (
        <button type="button" className="button primary" onClick={() => void install(keys(idle))}>{failed ? t("action.tryAgain") : t("tools.setUp")}</button>
      )}
      {onDismiss && !running.length && <button type="button" className="icon-button" aria-label={t("action.notNow")} title={t("action.notNow")} onClick={onDismiss}><X /></button>}
    </div>
  );
}

/** Every tool with its state, for the settings. */
export function ToolList({ tools }: { tools: Tools }) {
  const { missing, setups, update, refresh, checkUpdate, install, cancel } = tools;
  const [checked, setChecked] = useState(false);
  useEffect(() => {
    void refresh().then(() => setChecked(true));
    void checkUpdate();
  }, [refresh, checkUpdate]);

  if (!tools.tools || (!checked && !tools.tools.length)) return <p className="hint" role="status"><i className="spinner" />{t("tools.checking")}</p>;
  const idle = missing.filter((tool) => !isRunning(setups[tool.key!]));
  return (
    <>
      <ul className="tools">
        {tools.tools.map((tool) => {
          const setup = tool.key ? setups[tool.key] : undefined;
          const running = isRunning(setup);
          const canUpdate = tool.key === "yt-dlp" && tool.ready && update && !running;
          return (
            <li key={tool.name}>
              <span className={`tone-${tool.ready ? "ok" : "warn"}`}>{tool.ready ? <CircleCheck aria-label={t("tools.ready")} /> : <TriangleAlert aria-label={t("tools.missing")} />}</span>
              <div>
                <b>{title(tool)}</b>
                {setup && running ? (
                  <div className="setup-line"><SetupBar name={tool.name} setup={setup} /><small>{progressOf(setup).text}</small></div>
                ) : (
                  <small className={setup?.error ? "error" : undefined}>{setup?.error ? friendlyError(setup.error) : engineText(tool.detail)}</small>
                )}
              </div>
              {running && <button type="button" className="button" aria-label={t("tools.cancelOne", { name: tool.name })} onClick={() => cancel([tool.key!])}>{t("action.cancel")}</button>}
              {canUpdate && <button type="button" className="button" onClick={() => void install(["yt-dlp"])}>{t("tools.update", { version: update })}</button>}
            </li>
          );
        })}
      </ul>
      {idle.length > 0 && (
        <button type="button" className="button primary" onClick={() => void install(idle.map((tool) => tool.key!))}><Download />{t("tools.setUpNames", { names: names(idle), size: downloadSize(idle) })}</button>
      )}
      <p className="hint">{t("tools.about")}</p>
    </>
  );
}
