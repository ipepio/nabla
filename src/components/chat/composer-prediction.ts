// Pure inline-suggestion policy for the chat composer (issue #8).
//
// There is no model call here: the empty prompt uses one localized suggestion,
// and while typing the remainder is completed from recent prompts of the same
// conversation. Keeping this out of the SFC makes cursor, IME, key and
// replacement rules testable without a DOM.

export type PredictionKind = "empty" | "inline";

export interface ComposerPrediction {
  kind: PredictionKind;
  /** The full value the textarea would hold after accepting. */
  text: string;
  /** Only the part painted as ghost text, from the end of the typed text. */
  suffix: string;
}

export interface PredictionInput {
  text: string;
  /** Caret/selection from the live textarea; both default to the end. */
  caret?: number;
  selectionEnd?: number;
  candidates: readonly string[];
  emptySuggestion: string;
  disabled: boolean;
  composing: boolean;
  menuOpen: boolean;
  /** Inline completions are only painted while the input has focus. */
  focused?: boolean;
}

/**
 * The one suggestion painted for the current input, or `null`.
 *
 * An open `/`/`@` menu, an IME composition, or a selection that is not a
 * collapsed caret at the end always wins over a prediction: the human is doing
 * something else and ghost text must not steal the key. Exact prefix matching
 * means continuing to type naturally dismisses a suggestion that no longer fits.
 */
export function composerPrediction(input: PredictionInput): ComposerPrediction | null {
  if (input.disabled || input.composing || input.menuOpen) return null;
  if (input.text === "") {
    return input.emptySuggestion === ""
      ? null
      : { kind: "empty", text: input.emptySuggestion, suffix: input.emptySuggestion };
  }
  if (input.focused === false) return null;
  const end = input.text.length;
  if ((input.caret ?? end) !== end || (input.selectionEnd ?? end) !== end) return null;
  // A newline-bearing suggestion stays allowed; `whitespace-pre-wrap` paints it.
  const match = input.candidates.find(
    (candidate) =>
      candidate.length > input.text.length && candidate.startsWith(input.text),
  );
  return match === undefined
    ? null
    : { kind: "inline", text: match, suffix: match.slice(input.text.length) };
}

/** Whether a key accepts the prediction. Empty → uses only →; inline uses Tab or →. */
export function predictionAcceptsKey(
  prediction: ComposerPrediction | null,
  key: string,
  modifiers: { shift?: boolean; ctrl?: boolean; meta?: boolean; alt?: boolean } = {},
): boolean {
  if (prediction === null) return false;
  if (modifiers.shift || modifiers.ctrl || modifiers.meta || modifiers.alt) return false;
  if (prediction.kind === "empty") return key === "ArrowRight";
  return key === "ArrowRight" || key === "Tab";
}

/** What acceptance writes, and where the caret goes. */
export function applyPrediction(prediction: ComposerPrediction): { text: string; caret: number } {
  return { text: prediction.text, caret: prediction.text.length };
}

/** Newest first, unique, plain user prompts that can extend typed text. */
export function recentPromptCandidates(
  messages: readonly { role: string; text: string; images?: unknown[] }[],
  limit = 50,
): string[] {
  const seen = new Set<string>();
  const result: string[] = [];
  for (let i = messages.length - 1; i >= 0 && result.length < limit; i -= 1) {
    const message = messages[i];
    if (message.role !== "user" || (message.images?.length ?? 0) > 0) continue;
    const text = message.text.trim();
    if (text === "" || text.includes("\n") || seen.has(text)) continue;
    seen.add(text);
    result.push(text);
  }
  return result;
}
