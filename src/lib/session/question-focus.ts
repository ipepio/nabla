// An inbox selection can arrive before Vue has switched the visible composer.
// This hint selects a row only; it is never a response or an approval.
import { shallowRef } from "vue";

export const questionFocus = shallowRef<{ sessionId: string; requestId: string } | null>(null);

export function focusRequest(sessionId: string, requestId: string): void {
  questionFocus.value = { sessionId, requestId };
}
