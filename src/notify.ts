import {
  isPermissionGranted,
  requestPermission,
  sendNotification,
} from "@tauri-apps/plugin-notification";

/** Sends a native OS notification only when the window is hidden or unfocused. */
export async function sendSystemNotification(title: string, body: string): Promise<void> {
  if (!document.hidden && document.hasFocus()) return;
  try {
    let granted = await isPermissionGranted();
    if (!granted) {
      granted = (await requestPermission()) === "granted";
    }
    if (granted) {
      sendNotification({ title, body });
    }
  } catch {
    // Ignore when running outside Tauri (e.g. `pnpm dev`) or when notifications are unavailable.
  }
}
