// The only app-metadata import outside the UI: the version displayed by the
// What's New modal comes from Tauri's package metadata, not a hardcoded string.
import { getVersion } from "@tauri-apps/api/app";

/** The running app's package version (e.g. `0.4.15`). */
export function getAppVersion(): Promise<string> {
  return getVersion();
}
