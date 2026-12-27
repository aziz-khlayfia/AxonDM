import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { FormatQueryResult, VideoCapture } from "../models";

/** Look up the available formats of a captured video, again when a tool becomes ready. */
export function useFormatQuery(capture: VideoCapture, cookieBrowser: string | null, toolsReady: number) {
  const [result, setResult] = useState<FormatQueryResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    setResult(null);
    setError("");
    if (capture.kind === "file") return;
    let current = true;
    setLoading(true);
    invoke<FormatQueryResult>("query_formats", {
      url: capture.url,
      mediaUrl: capture.mediaUrl || null,
      headers: capture.headers || null,
      cookiesFromBrowser: cookieBrowser,
    })
      .then((found) => current && setResult(found))
      .catch((reason) => current && setError(String(reason)))
      .finally(() => current && setLoading(false));
    return () => {
      current = false;
    };
  }, [capture, cookieBrowser, toolsReady]);

  return { result, loading, error };
}
