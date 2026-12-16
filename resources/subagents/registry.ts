import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { type Child, type SpawnRequest, type ParentRef } from "./types.ts";
import { pickName } from "./profiles.ts";
import { publishManifest, nowIso } from "./manifest.ts";
import { spawnChild } from "./execution.ts";

export function createRegistry(pi: ExtensionAPI) {
  /**
   * This session's children, in start order. Per extension instance, which pi
   * scopes to one session: the registry is never shared across chats, and a
   * reload starts it empty (the manifest is what survives).
   */
  const children: Child[] = [];
  /** The last manifest failure, reported once in a tool result (see above). */
  let manifestError: string | undefined;
  // The parent's identity, learned from the first tool call. One copy keeps the
  // manifest key stable across every write of this instance, `session_shutdown`
  // included (a shutdown handler would otherwise have to guess it).
  let childrenParentPath: string | null = null;
  let childrenParentKey = "";

  const rememberParent = (parent: ParentRef) => {
    childrenParentPath = parent.path;
    childrenParentKey = parent.key;
  };

  const publish = (parent: ParentRef) => {
    const error = publishManifest(parent, children);
    if (error) manifestError = error;
  };

  const named = (name: string) =>
    children.find((child) => child.name === name) ??
    children.find((child) => child.name.toLowerCase() === name.toLowerCase());

  /** The children the human (and the host) still have to care about. */
  const running = () =>
    children.filter(
      (child) => child.status === "running" || child.status === "queued",
    );

  /**
   * A fresh name for a new child: the definition's name, suffixed when it is
   * taken (`review`, `review-2`) so one session can run the same agent twice
   * without `agent_cancel` becoming a guess.
   */
  const uniqueName = (base: string): string =>
    pickName(base, (candidate) => Boolean(named(candidate)));

  /** One line per child, the shape every status answer shares. */
  const describe = (child: Child): string =>
    `${child.name} [${child.agent}] ${child.status} — ${child.sessionPath}`;

  /** The trailing note a result carries when the manifest could not be written. */
  const manifestNote = (): string => {
    if (!manifestError) return "";
    const note = `\n\nNote: ${manifestError}.`;
    manifestError = undefined;
    return note;
  };

  /**
   * S6 has no exceptions, but a child that outlives its parent would: the run is
   * in-process, so a shutdown ends it anyway. Marking it here is what keeps the
   * host from showing a child as running forever after the chat was closed.
   */
  pi.on("session_shutdown", async () => {
    if (children.length === 0) return;
    const parent = { path: childrenParentPath, key: childrenParentKey };
    for (const child of running()) {
      child.status = "failed";
      child.endedAt = child.endedAt ?? nowIso();
      try {
        void child.session?.abort().catch(() => undefined);
      } catch {
        // The process is going away: nothing here can be repaired, and a throw
        // in shutdown would hide the manifest write below.
      }
      child.session = undefined;
    }
    publish(parent);
  });

  const launch = (request: SpawnRequest) => spawnChild(request, children, publish);
  return { children, rememberParent, publish, named, running, uniqueName, describe, manifestNote, launch };
}

export type Registry = ReturnType<typeof createRegistry>;
