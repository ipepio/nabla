import type { TranscriptCursor, TranscriptDelta } from "../contracts/types";
import type { ChatMessage } from "./session-store";

/** A follower belongs to one opening, not one id: reopening the same child must
 * not accept a late answer from the previous view. No interval lives here. */
export function followSubagentTranscript(
  sessionId: string,
  read: (id: string, cursor: TranscriptCursor | null) => Promise<TranscriptDelta>,
  paint: (messages: ChatMessage[]) => void,
  settled: (error: unknown | null) => void,
) {
  let cursor: TranscriptCursor | null = null;
  let messages: ChatMessage[] = [];
  let sequence = 0;
  let closed = false;
  let reading = false;
  let finalRead = false;

  async function refresh(finished = false): Promise<void> {
    if (closed) return;
    if (reading) {
      // A status observation can arrive while a pre-completion read is in flight.
      // Ordinary overlapping ticks are redundant, but this last read is not.
      finalRead ||= finished;
      return;
    }
    reading = true;
    try {
      do {
        finalRead = false;
        try {
          const delta = await read(sessionId, cursor);
          if (closed) return;
          cursor = delta.cursor;
          if (delta.messages.length || (delta.reset && messages.length)) {
            const added: ChatMessage[] = delta.messages.map(({ role, text, at, images }) => ({
              id: `subagent:${sessionId}:${sequence++}`,
              role, text, at,
              ...(images?.length ? { images } : {}),
            }));
            // Never renumber surviving messages when the oldest turn rolls off.
            messages = (delta.reset ? added : messages.concat(added)).slice(-delta.limit);
            paint(messages);
          }
          settled(null);
        } catch (error) {
          if (!closed) settled(error);
        }
      } while (!closed && finalRead);
    } finally {
      reading = false;
    }
  }

  return { refresh, close: () => { closed = true; } };
}
