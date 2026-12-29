// First-run-per-version What's New bookkeeping. The release notes are bundled
// with the webview (no network), and localStorage only stores the last version
// the human dismissed — never conversation content or credentials.
import notes415 from "../locales/release-notes/0.4.15.json";
import notes500 from "../locales/release-notes/0.5.0.json";
import notes600 from "../locales/release-notes/0.6.0.json";
import notes700 from "../locales/release-notes/0.7.0.json";

export interface LocalizedText {
  en: string;
  es: string;
}

export interface ReleaseNotesSection {
  id: string;
  title: LocalizedText;
  items: { en: string[]; es: string[] };
}

export interface ReleaseNotes {
  version: string;
  date?: string;
  title: LocalizedText;
  summary: LocalizedText;
  sections: ReleaseNotesSection[];
}

/** Versions ship their notes in the bundle; add one entry per release. */
const CATALOGUE: ReleaseNotes[] = [notes700, notes600, notes500, notes415];

/** Exported for deterministic tests and so a future release adds one line. */
export function isSemanticVersion(value: string): boolean {
  return /^\d+\.\d+\.\d+$/.test(value);
}

export function normalizeVersion(value: string): string {
  return value.trim().replace(/^v/i, "");
}

/** Compare semver-ish numeric triples; ignores pre-release/build suffixes. */
export function versionParts(value: string): [number, number, number] | null {
  const match = normalizeVersion(value).match(/^(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$/);
  if (!match) return null;
  return [Number(match[1]), Number(match[2]), Number(match[3])];
}

export function isNewerVersion(candidate: string, current: string | null): boolean {
  if (!current) return true;
  const a = versionParts(candidate);
  const b = versionParts(current);
  if (!a || !b) return normalizeVersion(candidate) !== normalizeVersion(current);
  for (let i = 0; i < 3; i += 1) {
    if (a[i] !== b[i]) return a[i] > b[i];
  }
  return false;
}

const STORAGE_KEY = "nabla.whatsNew.seenVersion";

function safeStorage(): Storage | null {
  try {
    return typeof window !== "undefined" && window.localStorage ? window.localStorage : null;
  } catch {
    return null;
  }
}

export function seenVersion(): string | null {
  try {
    return safeStorage()?.getItem(STORAGE_KEY) ?? null;
  } catch {
    return null;
  }
}

export function markVersionSeen(version: string): void {
  try {
    safeStorage()?.setItem(STORAGE_KEY, normalizeVersion(version));
  } catch {
    // Storage can be unavailable in a restricted webview; the modal still opens.
  }
}

/** Whether the app version is already known and older; avoids a future-notes modal. */
export function shouldShowWhatsNew(current: string, seen: string | null): boolean {
  if (!isSemanticVersion(normalizeVersion(current))) return false;
  if (!seen) return true;
  return isNewerVersion(current, seen);
}

export function releaseNotesFor(version: string): ReleaseNotes | null {
  const wanted = normalizeVersion(version);
  return CATALOGUE.find((notes) => notes.version === wanted) ?? null;
}

/**
 * Resolve what to show for an app launch. Returns `null` when the current
 * version was already seen or the release has no bundled notes.
 */
export function whatsNewToShow(current: string, seen: string | null = seenVersion()): ReleaseNotes | null {
  const normalized = normalizeVersion(current);
  if (!shouldShowWhatsNew(normalized, seen)) return null;
  return releaseNotesFor(normalized);
}
