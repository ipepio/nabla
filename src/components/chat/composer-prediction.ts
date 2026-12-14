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
  if (/(?:^|\s)[/@]\S*$/.test(input.text)) return null;
  const suffix = localSuffix(input.text, input.candidates);
  return suffix ? { kind: "inline", text: input.text + suffix, suffix } : null;
}

// Common phrases also work in a new conversation. No model, network, or draft storage.
const phrases = [
  "continúa con el siguiente paso", "implementa los cambios", "revisa los cambios",
  "analiza el código", "explica cómo funciona", "ejecuta las pruebas", "corrige los errores",
  "puedes revisar", "quiero que", "haz un resumen", "crea una función", "cómo puedo", "hola, ¿puedes ayudarme con ",
  "continue with the next step", "implement the changes", "review the changes", "explain how this works",
  "run the tests", "fix the errors", "can you review", "please check", "create a function", "how do I", "hello, can you help me with ",
];
function localSuffix(text: string, recent: readonly string[]): string {
  const prefix = text.toLowerCase();
  for (const source of [recent, phrases]) {
    const match = source.find(item => item.length > text.length && item.toLowerCase().startsWith(prefix));
    if (match) return match.slice(text.length, text.length + 100);
  }
  // Complete a word even when the start of this sentence has never been typed.
  const word = prefix.match(/(?:^|\s)(\p{L}{3,})$/u)?.[1];
  if (!word) return "";
  for (const source of [recent, phrases]) {
    for (const item of source) {
      for (const token of item.matchAll(/\p{L}+/gu)) {
        if (token[0].length > word.length && token[0].toLowerCase().startsWith(word))
          return token[0].slice(word.length);
      }
    }
  }
  return "";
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
    if (!text || text.length > 500 || /[\r\n]/.test(text) || seen.has(text)) continue;
    seen.add(text);
    result.push(text);
  }
  return result;
}
