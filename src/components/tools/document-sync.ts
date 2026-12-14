import type { DocumentRead } from "../../contracts/types";

// Even a file with identical size and timestamps may have different bytes.
const VERIFY_INTERVAL_MS = 30_000;

/** One conditional reader per editor. Never reuse a revision across files or saves. */
export function createDocumentSync(
  read: (path: string, revision: string | null) => Promise<DocumentRead | null>,
  now = () => performance.now(),
) {
  let generation = 0;
  let revision: string | null = null;
  let verifiedAt = 0;
  let inFlight = false;
  let verifyNext = false;

  function reset(known: string | null = null): void {
    generation++;
    revision = known;
    verifiedAt = now();
    verifyNext = false;
  }

  async function poll(
    path: string,
    stillCurrent: () => boolean,
    apply: (text: string) => void,
    force = false,
  ): Promise<void> {
    verifyNext ||= force;
    if (inFlight) return;
    inFlight = true;
    const request = generation;
    const verify = verifyNext || now() - verifiedAt >= VERIFY_INTERVAL_MS;
    verifyNext = false;
    try {
      const snapshot = await read(path, verify ? null : revision);
      if (request !== generation || !stillCurrent() || snapshot === null) return;
      apply(snapshot.content);
      revision = snapshot.revision;
      verifiedAt = now();
    } catch {
      // A replacement may be in progress. Try again on the next visible tick.
      if (request === generation) verifyNext = true;
    } finally {
      inFlight = false;
    }
  }

  return { reset, poll };
}
