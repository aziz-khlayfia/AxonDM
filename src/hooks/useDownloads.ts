import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { friendlyError } from "../errors";
import { t } from "../i18n";
import { displayName, DownloadAction, DownloadItem as Item, StartRequest } from "../models";
import { sendSystemNotification } from "../notify";

export type Notify = (message: string, tone?: "ok" | "danger") => void;

type UseDownloadsOptions = {
  onNotice: Notify;
};

export function useDownloads({ onNotice }: UseDownloadsOptions) {
  const [items, setItems] = useState<Item[]>([]);
  const [conflictRequest, setConflictRequest] = useState<StartRequest | null>(null);
  const latest = useRef(items);
  latest.current = items;

  // Initial downloads load and event listeners
  useEffect(() => {
    let unlistenAll: Array<() => void> = [];

    Promise.all([
      listen<Item>("progress-update", ({ payload }) => {
        const known = latest.current.find((x) => x.id === payload.id);
        if (payload.status === "Completed" && known && known.status !== "Completed") {
          const message = t("notice.ready", { name: displayName(payload.name) });
          onNotice(message, "ok");
          void sendSystemNotification("AxonDM", message);
        }
        setItems((old) => {
          const current = old.find((x) => x.id === payload.id);
          if (!current) return [payload, ...old];
          // Keep a requested pause or stop visible until the engine confirms it.
          const status =
            ["Pausing", "Stopping"].includes(current.status) &&
            ["Queued", "Downloading"].includes(payload.status)
              ? current.status
              : payload.status;
          return old.map((x) =>
            x === current ? { ...x, ...payload, status } : x,
          );
        });
      }),
      listen<{ id: string; error: string }>("download-error", (e) => {
        const name = latest.current.find((x) => x.id === e.payload.id)?.name;
        // The full reason stays available in the details panel.
        const message = t("notice.failed", { name: displayName(name ?? t("notice.unnamed")) });
        onNotice(message, "danger");
        void sendSystemNotification("AxonDM", message);
      }),
    ]).then((handlers) => {
      unlistenAll = handlers;
    });

    invoke<Item[]>("get_downloads")
      .then((rows) =>
        setItems((current) => {
          const ids = new Set(rows.map((row) => row.id));
          const merged = rows.map((row) => ({
            ...row,
            ...current.find((latest) => latest.id === row.id),
          }));
          return [...merged, ...current.filter((row) => !ids.has(row.id))];
        }),
      )
      .catch((e) => onNotice(t("notice.loadDownloads", { reason: friendlyError(e) }), "danger"));

    return () => {
      unlistenAll.forEach((fn) => fn());
    };
  }, [onNotice]);

  async function launchDownload(
    request: StartRequest,
    conflictAction?: "replace" | "rename",
  ): Promise<Item | null> {
    try {
      const item =
        request.kind === "video"
          ? await invoke<Item>("start_video_download", {
              url: request.url,
              mediaUrl: request.mediaUrl || null,
              audioUrl: request.audioUrl || null,
              captureId: request.captureId || null,
              title: request.title,
              directory: request.directory || null,
              cookiesFromBrowser: request.cookiesFromBrowser || null,
              conflictAction: conflictAction || null,
              headers: request.headers || null,
              sourceType: request.sourceType || null,
              formatId: request.formatId || null,
            })
          : await invoke<Item>("start_download", {
              url: request.url,
              directory: request.directory || null,
              suggestedFilename: request.filename || null,
              conflictAction: conflictAction || null,
            });

      setItems((rows) => {
        const latest = rows.find((row) => row.id === item.id);
        return [{ ...item, ...latest }, ...rows.filter((row) => row.id !== item.id)];
      });
      setConflictRequest(null);
      return item;
    } catch (error) {
      if (String(error).includes("FILE_EXISTS")) {
        setConflictRequest(request);
      } else {
        onNotice(t("notice.start", { reason: friendlyError(error) }), "danger");
      }
      return null;
    }
  }

  async function action(id: string, kind: DownloadAction) {
    if (kind === "prioritize") {
      await invoke("prioritize_download", { id })
        .then(() => onNotice(t("notice.next")))
        .catch((e) => onNotice(friendlyError(e), "danger"));
      return;
    }
    const pending = { pause: "Pausing", resume: "Queued", stop: "Stopping" }[kind];
    const previous = latest.current.find((row) => row.id === id)?.status;
    const setStatus = (from: string | undefined, to: string) =>
      setItems((rows) =>
        rows.map((row) =>
          row.id === id && row.status === from ? { ...row, status: to } : row,
        ),
      );
    // Update before calling the engine, so its own events always have the last word.
    setStatus(previous, pending);
    try {
      await invoke(`${kind}_download`, { id });
    } catch (e) {
      if (previous) setStatus(pending, previous);
      onNotice(friendlyError(e), "danger");
    }
  }

  async function remove(ids: string[], deleteFiles: boolean) {
    try {
      const { removed, errors } = await invoke<{ removed: string[]; errors: string[] }>(
        "remove_downloads",
        { ids, deleteFiles },
      );
      setItems((rows) => rows.filter((row) => !removed.includes(row.id)));
      if (errors.length) onNotice(friendlyError(errors[0]), "danger");
      else onNotice(t("notice.removed", { count: removed.length }));
    } catch (error) {
      onNotice(friendlyError(error), "danger");
    }
  }

  async function move(ids: string[], targetDirectory: string) {
    try {
      const moved = await invoke<{ moved_count: number; skipped_count: number }>(
        "move_downloads",
        { ids, targetDirectory },
      );
      setItems(await invoke<Item[]>("get_downloads"));
      const skipped = moved.skipped_count ? [t("notice.skipped", { count: moved.skipped_count })] : [];
      onNotice([t("notice.moved", { count: moved.moved_count }), ...skipped].join(" · "));
    } catch (error) {
      onNotice(t("notice.move", { reason: friendlyError(error) }), "danger");
    }
  }

  return {
    items,
    conflictRequest,
    setConflictRequest,
    launchDownload,
    action,
    remove,
    move,
  };
}
