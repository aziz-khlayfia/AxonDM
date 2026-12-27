import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ToolSetup, ToolStatus } from "../models";

/** State of the helper programs. It lives with the app, so closing a dialog stops nothing. */
export function useTools() {
  const [tools, setTools] = useState<ToolStatus[] | null>(null);
  const [setups, setSetups] = useState<Record<string, ToolSetup>>({});
  const [update, setUpdate] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    await invoke<ToolStatus[]>("check_tools").then(setTools).catch(() => setTools([]));
  }, []);

  /** Asks GitHub for the newest yt-dlp, so only call it when somebody looks at the tools. */
  const checkUpdate = useCallback(async () => {
    await invoke<string | null>("check_ytdlp_update").then(setUpdate).catch(() => setUpdate(null));
  }, []);

  useEffect(() => {
    void refresh();
    const progress = listen<ToolSetup & { key: string }>("tool-setup", ({ payload }) =>
      // A late message must not bring back a setup that has ended.
      setSetups((all) => (all[payload.key] && !all[payload.key].error ? { ...all, [payload.key]: payload } : all)),
    );
    return () => void progress.then((stop) => stop());
  }, [refresh]);

  const install = useCallback(async (keys: string[]) => {
    const waiting: ToolSetup = { downloaded: 0, total: null, checking: false };
    setSetups((all) => ({ ...all, ...Object.fromEntries(keys.map((key) => [key, waiting])) }));
    await Promise.all(keys.map(async (key) => {
      let error = "";
      try {
        if (await invoke<boolean>("install_tool", { key }) && key === "yt-dlp") setUpdate(null);
      } catch (reason) {
        error = String(reason);
      }
      await refresh();
      setSetups(({ [key]: _, ...others }) => (error ? { ...others, [key]: { ...waiting, error } } : others));
    }));
  }, [refresh]);

  const cancel = useCallback((keys: string[]) => {
    keys.forEach((key) => void invoke("cancel_tool_setup", { key }));
  }, []);

  const missing = (tools ?? []).filter((tool) => tool.key && !tool.ready);
  return { tools, missing, setups, update, refresh, checkUpdate, install, cancel };
}

export type Tools = ReturnType<typeof useTools>;
