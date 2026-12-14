// One-shot next-prompt suggestion helper. Runs through Nabla's bundled Node
// with the Pi SDK resolved from the embedded runtime. It never creates an agent
// session, never supplies tools and never writes conversation history.
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const MAX_OUTPUT_CHARS = 500;
const DEFAULT_MAX_TOKENS = 96;
const DEFAULT_TIMEOUT_MS = 10_000;

const SYSTEM_PROMPT = [
  "You suggest the user's next chat message after an assistant reply.",
  "Answer with only that next prompt as plain text, on one line.",
  "Use the same language as the conversation. No quotes, no markdown, no explanation.",
  "Do not mention that you are an AI or that you are suggesting. Do not call tools.",
].join(" ");

function emit(suggestion) {
  const text = typeof suggestion === "string" ? suggestion.trim() : "";
  process.stdout.write(
    JSON.stringify({ suggestion: text === "" ? null : text.slice(0, MAX_OUTPUT_CHARS) }) + "\n",
  );
}

function readInput() {
  const raw = readFileSync(0, "utf8");
  const value = JSON.parse(raw);
  if (!value || typeof value !== "object") throw new Error("invalid helper input");
  return value;
}

function boundedInteger(value, fallback, min, max) {
  return Number.isInteger(value) && value >= min ? Math.min(value, max) : fallback;
}

function conversationPrompt(userText, assistantText) {
  const parts = [
    "The last completed turn of the conversation is below.",
    `<user>\n${userText}\n</user>`,
    `<assistant>\n${assistantText}\n</assistant>`,
    "Write the user's next prompt as plain text.",
  ];
  return parts.join("\n\n");
}

async function main() {
  const input = readInput();
  const provider = typeof input.provider === "string" ? input.provider.trim() : "";
  const modelId = typeof input.modelId === "string" ? input.modelId.trim() : "";
  const userText = typeof input.userText === "string" ? input.userText : "";
  const assistantText = typeof input.assistantText === "string" ? input.assistantText : "";
  if (!provider || !modelId) throw new Error("missing provider or model id");
  if (userText.trim() === "" && assistantText.trim() === "") return null;

  const entry = process.env.NABLA_PI_CODING_AGENT_ENTRY || "";
  if (!entry) throw new Error("missing Pi SDK entry");
  const { ModelRuntime } = await import(pathToFileURL(entry).href);
  if (typeof ModelRuntime !== "function") throw new Error("Pi SDK missing ModelRuntime");

  const runtime = await ModelRuntime.create({
    authPath: typeof input.authPath === "string" && input.authPath !== "" ? input.authPath : undefined,
    modelsPath: typeof input.modelsPath === "string" && input.modelsPath !== "" ? input.modelsPath : undefined,
    allowModelNetwork: false,
  });
  const model = runtime.getModel(provider, modelId);
  if (!model) throw new Error(`model not found: ${provider}/${modelId}`);

  const maxTokens = boundedInteger(input.maxTokens, DEFAULT_MAX_TOKENS, 1, 256);
  const timeoutMs = boundedInteger(input.timeoutMs, DEFAULT_TIMEOUT_MS, 100, 60_000);
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const message = await runtime.completeSimple(
      model,
      {
        systemPrompt: SYSTEM_PROMPT,
        messages: [
          {
            role: "user",
            content: conversationPrompt(userText, assistantText),
            timestamp: Date.now(),
          },
        ],
      },
      {
        maxTokens,
        temperature: 0.2,
        signal: controller.signal,
        timeoutMs,
        maxRetries: 0,
        toolChoice: "none",
        reasoning: "off",
        disableContinuation: true,
      },
    );
    if (
      !message ||
      message.stopReason === "error" ||
      message.stopReason === "aborted" ||
      message.stopReason === "toolUse"
    ) {
      if (message?.errorMessage) process.stderr.write(`${message.errorMessage}\n`);
      return null;
    }
    const text = Array.isArray(message.content)
      ? message.content
          .filter((part) => part && part.type === "text" && typeof part.text === "string")
          .map((part) => part.text)
          .join("")
          .trim()
      : "";
    return text === "" ? null : text.slice(0, MAX_OUTPUT_CHARS);
  } finally {
    clearTimeout(timer);
  }
}

main()
  .then((suggestion) => {
    emit(suggestion);
    process.exitCode = 0;
  })
  .catch((error) => {
    process.stderr.write(
      `nabla-suggest-next-prompt: ${error instanceof Error ? error.message : String(error)}\n`,
    );
    emit(null);
    process.exitCode = 0;
  });
