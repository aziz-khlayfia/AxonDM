import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { DownloadItem, DownloadPart, isActive } from "../models";

const SAMPLES = 60;

/** Parts and one minute of speed history of the selected download. */
export function useTransferDetails(items: DownloadItem[], selectedId: string | null) {
  const [parts, setParts] = useState<DownloadPart[]>([]);
  const status = items.find((item) => item.id === selectedId)?.status;
  const [, redraw] = useState(0);
  const latest = useRef(items);
  latest.current = items;
  const history = useRef(new Map<string, number[]>());

  useEffect(() => {
    setParts([]);
    if (!selectedId) return;
    const unlisten = listen<{ id: string; parts: DownloadPart[] }>("parts-update", ({ payload }) => {
      if (payload.id === selectedId) setParts(payload.parts);
    });
    return () => void unlisten.then((stop) => stop());
  }, [selectedId]);

  // A download that is not running sends no events, so read what it saved.
  useEffect(() => {
    if (!selectedId || !status || isActive(status)) return;
    let current = true;
    invoke<DownloadPart[]>("get_parts", { id: selectedId })
      .then((saved) => current && setParts(saved))
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [selectedId, status]);

  useEffect(() => {
    const timer = window.setInterval(() => {
      const running = latest.current.filter((item) => item.status === "Downloading");
      for (const item of running) {
        const samples = history.current.get(item.id) ?? [];
        history.current.set(item.id, [...samples, item.speed ?? 0].slice(-SAMPLES));
      }
      if (running.length) redraw((count) => count + 1);
    }, 1000);
    return () => window.clearInterval(timer);
  }, []);

  return { parts, speeds: (selectedId && history.current.get(selectedId)) || [] };
}
