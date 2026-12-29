import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AppUpdateInfo } from "../models";

export function useAppUpdate() {
  const [info, setInfo] = useState<AppUpdateInfo | null>(null);
  const [checking, setChecking] = useState(false);
  const [checked, setChecked] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [dismissed, setDismissed] = useState(false);

  const check = useCallback(async (force = true) => {
    setChecking(true);
    setError(null);
    try {
      const result = await invoke<AppUpdateInfo>("check_app_update", { force });
      setInfo(result);
      setChecked(true);
      if (result.latest && force) setDismissed(false);
    } catch (reason) {
      if (force) setError(String(reason));
    } finally {
      setChecking(false);
    }
  }, []);

  useEffect(() => {
    void check(false);
  }, [check]);

  const openRelease = useCallback(() => {
    void invoke("open_release_page").catch(() => {});
  }, []);

  const dismiss = useCallback(() => setDismissed(true), []);

  return { info, checking, checked, error, dismissed, check, openRelease, dismiss };
}

export type AppUpdate = ReturnType<typeof useAppUpdate>;
