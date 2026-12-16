import { CONFIG_DIR_NAME } from "@earendil-works/pi-coding-agent";
import { createHash, randomUUID } from "node:crypto";
import { mkdirSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { type Child, type ParentRef, type ManifestEntry } from "./types.ts";

// ── the child session (H1.3) ────────────────────────────────────────────────

/** `<NABLA_DATA_DIR>`, or `undefined` when the host did not provide one. */
export function dataDir(): string | undefined {
  const dir = process.env.NABLA_DATA_DIR;
  return typeof dir === "string" && dir.trim() !== "" ? dir : undefined;
}

/**
 * Where a child writes its JSONL.
 *
 * Under the data dir, as H1.3 decided: deterministic, outside the workspace, and
 * next to the manifests the host reads. A session started without a data dir
 * (the extension loaded by hand in a terminal) still gets somewhere durable —
 * `<cwd>/.pi/subagent-sessions` — and simply publishes no manifest, because the
 * host it would publish to is not running.
 */
export function childSessionDir(cwd: string): string {
  const dir = dataDir();
  if (dir) return join(dir, "sessions", "subagents");
  return join(cwd, CONFIG_DIR_NAME, "subagent-sessions");
}

/**
 * The parent's identity for the registry and the manifest.
 *
 * `ctx.sessionManager.getSessionFile()` is the parent's own JSONL path — the one
 * field the host needs, and it is available in every tool context (H2). A session
 * with no file (an in-memory one) is not linked to anything: children still run,
 * keyed by the workspace, and the manifest they publish carries
 * `parentSessionPath: null`, which the host skips on purpose instead of guessing.
 */
export function parentRefOf(ctx: { sessionManager: { getSessionFile(): string | undefined }; cwd: string }): ParentRef {
  const path = ctx.sessionManager.getSessionFile() ?? null;
  if (path) return { path, key: path };
  return { path: null, key: `workspace:${ctx.cwd}` };
}

/**
 * Rewrites the manifest of one parent (H3, the host contract).
 *
 * Synchronous on purpose: it is called from `session_shutdown` too, where an
 * async write would race the process going away. A failure is remembered and
 * reported in the next tool result instead of thrown — losing the manifest
 * degrades the host's view of the children, it does not break their run.
 */
export function publishManifest(
  parent: ParentRef,
  children: Child[],
): string | undefined {
  const dir = dataDir();
  if (!dir) return undefined;
  try {
    const target = join(dir, "subagents");
    mkdirSync(target, { recursive: true });
    const digest = createHash("sha256").update(parent.key).digest("hex");
    const file = join(target, `${digest.slice(0, 32)}.json`);
    const entries: ManifestEntry[] = children.map((child) => ({
      name: child.name,
      agent: child.agent,
      sessionPath: child.sessionPath,
      status: child.status,
      startedAt: child.startedAt,
      endedAt: child.endedAt,
      parentSessionPath: parent.path,
    }));
    // A partial manifest looks like a stopped child to the live transcript poll.
    // Publish atomically; the host only scans .json files, never the temporary one.
    const temporary = `${file}.${randomUUID()}.tmp`;
    try {
      writeFileSync(temporary, `${JSON.stringify(entries, null, 2)}\n`, "utf8");
      renameSync(temporary, file);
    } catch (error) {
      try { unlinkSync(temporary); } catch { /* best-effort cleanup */ }
      throw error;
    }
    return undefined;
  } catch (err) {
    const detail = err instanceof Error ? err.message : String(err);
    return `the subagent manifest could not be written (${detail}), so Nabla's sidebar will not show this child`;
  }
}

/** One ISO-8601 stamp, the same shape the store and the app use. */
export function nowIso(): string {
  return new Date().toISOString();
}
