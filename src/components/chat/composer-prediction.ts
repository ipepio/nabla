// Pure inline-suggestion policy for the chat composer (issue #8).
//
// The optional follow-up is supplied by the parent for the empty state only.
// Typed text is matched against local phrases and recent user messages only.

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
  /** Local inline completions while typing; `false` turns them off. Defaults on. */
  predictiveText?: boolean;
  /** Inline completions are only painted while the input has focus. */
  focused?: boolean;
}

/**
 * The one suggestion painted for the current input, or `null`.
 *
 * An open `/`/`@` menu, an IME composition, or a selection that is not a
 * collapsed caret at the end always wins over a prediction: the human is doing
 * something else and ghost text must not steal the key.
 */
export function composerPrediction(input: PredictionInput): ComposerPrediction | null {
  if (input.disabled || input.composing || input.menuOpen) return null;
  if (input.text === "") {
    return input.emptySuggestion === ""
      ? null
      : { kind: "empty", text: input.emptySuggestion, suffix: input.emptySuggestion };
  }
  if (input.predictiveText === false) return null;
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
  "puedes revisar", "quiero que revises", "haz un resumen", "crea una función", "cómo puedo mejorar",
  "vamos a probar los cambios", "a ver cómo se comporta", "ahora vamos a probar", "ahora quiero que",
  "me gustaría que", "tengo que revisar", "prueba el funcionamiento", "comprueba que funciona",
  "el texto predictivo", "el siguiente paso", "qué te parece", "cómo lo podemos mejorar",
  "podrías comprobar si", "ayúdame a entender", "necesito que revises", "vuelve a ejecutar las pruebas",
  "los últimos cambios", "dime si hay errores", "hola, ¿puedes ayudarme con ",
  "continue with the next step", "implement the changes", "review the changes", "explain how this works",
  "run the tests", "fix the errors", "can you review", "please check", "create a function", "how do I",
  "let me know if", "let's try the changes", "check if it works", "I would like to", "could you explain",
  "we should check", "what do you think", "help me understand", "hello, can you help me with ",
];

// Index the words following each 1–3 word context once per history snapshot.
// Never bridge punctuation, commands, paths or line breaks. Store only short spans.
type Choice = { words: string[]; count: number };
type Index = Map<string, Map<string, Choice>>;
const indexes = new WeakMap<readonly string[], Index>();
const fold = (text: string) => text.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "");

function indexFor(source: readonly string[]): Index {
  const cached = indexes.get(source);
  if (cached) return cached;
  const index: Index = new Map();
  for (const message of source) {
    const plain = message.replace(/\S*[/@_:=\d]\S*/gu, ".");
    for (const part of plain.split(/[^\p{L}\p{M} '’]+/u)) {
      const words = part.trim().split(/ +/);
      const keys = words.map(fold);
      for (let i = 0; i < words.length; i++) {
        if (!keys[i] || keys[i].length > 32) continue;
        for (let n = 0; n <= Math.min(i, 3); n++) {
          const context = keys.slice(i - n, i).join(" ");
          let choices = index.get(context);
          if (!choices) {
            choices = new Map();
            index.set(context, choices);
          }
          const existing = choices.get(keys[i]);
          if (existing) {
            if (n > 0) existing.count++;
          } else {
            const span = words.slice(i, i + 3);
            while (span.join(" ").length > 64) span.pop();
            choices.set(keys[i], { words: span, count: 1 });
          }
        }
      }
    }
  }
  indexes.set(source, index);
  return index;
}

function localSuffix(text: string, recent: readonly string[]): string {
  const tail = text.slice(-180).match(/[\p{L}\p{M} '’]+$/u)?.[0].trimStart();
  if (!tail) return "";
  const words = fold(tail).split(/ +/).slice(-4);
  const partial = words.pop()!;
  if (!words.length && partial.length < 2) return "";
  const sources = [indexFor(recent), indexFor(phrases)];
  // An exact final word can already suggest what follows, even before Space.
  // Prefer a longer context over a newer but unrelated matching word.
  for (let n = Math.min(3, words.length + (partial ? 1 : 0)); n >= 0; n--) {
    if (n === 0 && partial.length < 2) break;
    for (const index of sources) {
      const exact = partial && n > 0 && (n > 1 || partial.length >= 3);
      if (exact) {
        const next = best(index.get([...words, partial].slice(-n).join(" ")), "");
        if (next) return " " + next.words.join(" ");
      }
      if (n > words.length) continue;
      const key = n ? words.slice(-n).join(" ") : "";
      if (n === 1 && key.length < 2 && !partial) continue;
      const choice = best(index.get(key), partial);
      if (!choice) continue;
      const span = n === 0 && words.length ? choice.words[0] : choice.words.join(" ");
      return span.slice(partial.length);
    }
  }
  return "";
}

function best(choices: Map<string, Choice> | undefined, prefix: string): Choice | undefined {
  let winner: Choice | undefined;
  if (!choices) return;
  for (const [word, choice] of choices) {
    if (word.length <= prefix.length || !word.startsWith(prefix)) continue;
    if (!winner || choice.count > winner.count) winner = choice;
  }
  return winner;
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
