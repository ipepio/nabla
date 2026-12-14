// Issue #5: a user turn's images survive the Rust transcript/preview seam
// and reach the chat bubble, including after a session is reopened and for a
// live ACP send. The stored preview keeps only a `hasImages` marker, so an image
// preview hydrates its base64 from the JSONL file and a text preview keeps the
// disk-free fast path. The store is the real one; only its command seam is stubbed.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const projectRoot = pathToFileURL(
  path.resolve(import.meta.dirname, "..") + path.sep,
).href;
const commandsStub = new URL("./support/commands-stub.ts", import.meta.url).href;

/** Node refuses a JSON module import without the attribute; the bundler accepts it. */
function withJsonAttribute(resolved: import("node:module").ResolveFnOutput) {
  if (!resolved.url.endsWith(".json")) return resolved;
  return { ...resolved, importAttributes: { type: "json" } };
}

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (/^(\.\.?\/)+contracts\/commands$/.test(specifier) || specifier === "@/contracts/commands") {
      return nextResolve(commandsStub, context);
    }
    if (specifier.startsWith("@/")) {
      const mapped = new URL("src/" + specifier.slice(2), projectRoot);
      const target = existsSync(fileURLToPath(mapped)) ? mapped.href : `${mapped.href}.ts`;
      return withJsonAttribute(nextResolve(target, context));
    }
    if (!path.extname(specifier) && specifier.startsWith(".")) {
      const candidate = new URL(specifier + ".ts", context.parentURL);
      if (existsSync(fileURLToPath(candidate))) {
        return withJsonAttribute(nextResolve(candidate, context));
      }
    }
    return withJsonAttribute(nextResolve(specifier, context));
  },
});

const { selectSession, sendUserTurn, sessionBuffer } = await import(
  "../src/lib/session-store.ts"
);
const stub = await import("./support/commands-stub.ts");

const IMAGE = { mimeType: "image/png", data: "AAAA" };

function summary(id: number) {
  return {
    id,
    workspaceId: 9,
    piSessionPath: `/tmp/${id}.jsonl`,
    title: null,
    model: null,
    startedAt: "2026-12-12T00:00:00Z",
    updatedAt: "2026-12-12T00:00:00Z",
    parentSessionId: null,
  };
}

test("reopening a session paints the images pi stored in its transcript", async () => {
  const id = 501;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([
    {
      role: "user",
      text: "",
      at: null,
      images: [IMAGE],
    },
  ]);
  stub.setLiveSessionIds([String(id)]);

  await selectSession(summary(id));

  const prompt = sessionBuffer(String(id))?.transcript[0];
  assert.equal(prompt?.role, "user");
  assert.equal(prompt?.text, "", "an image-only turn keeps its empty text");
  assert.deepEqual(prompt?.images, [IMAGE]);
});

test("a text-only preview still paints without reading the JSONL", async () => {
  const id = 502;
  stub.setSessionPreview([
    {
      role: "user",
      text: "hola",
      reasoning: null,
      at: null,
    },
  ]);
  // If the preview paints, this file transcript must never replace it.
  stub.setSessionTranscript([
    { role: "user", text: "from the file", at: null },
  ]);
  stub.setLiveSessionIds([String(id)]);
  stub.resetTranscriptReads();

  await selectSession(summary(id));

  const prompt = sessionBuffer(String(id))?.transcript[0];
  assert.equal(prompt?.text, "hola");
  assert.equal(prompt?.images, undefined);
  assert.equal(stub.transcriptReadCount(), 0, "the fast path never touches the file");
});

test("reopening an image preview hydrates from the JSONL and keeps its reasoning", async () => {
  const id = 504;
  stub.setSessionPreview([
    {
      role: "user",
      text: "mira\nImages: 1",
      reasoning: null,
      at: "2026-12-12T10:00:00Z",
      hasImages: true,
    },
    {
      role: "assistant",
      text: "listo",
      reasoning: "pensado",
      at: "2026-12-12T10:00:02Z",
    },
  ]);
  stub.setSessionTranscript([
    { role: "user", text: "mira", at: "2026-12-12T10:00:00Z", images: [IMAGE] },
    { role: "tool", text: "read x", at: null },
    { role: "assistant", text: "listo", at: "2026-12-12T10:00:02Z" },
  ]);
  stub.setLiveSessionIds([String(id)]);
  stub.resetTranscriptReads();

  await selectSession(summary(id));

  const transcript = sessionBuffer(String(id))?.transcript ?? [];
  assert.equal(stub.transcriptReadCount(), 1, "the marker triggers exactly one file read");
  assert.equal(transcript[0]?.text, "mira\nImages: 1", "the preview keeps its text");
  assert.deepEqual(transcript[0]?.images, [IMAGE], "the file supplies the payload");
  assert.equal(transcript[1]?.text, "listo");
  assert.equal(transcript[1]?.reasoning, "pensado", "the file never stored the reasoning");
});

test("an image preview with no reliable match falls back to the JSONL", async () => {
  const id = 505;
  stub.setSessionPreview([
    {
      role: "user",
      text: "mira\nImages: 1",
      reasoning: null,
      at: null,
      hasImages: true,
    },
    {
      role: "assistant",
      text: "respuesta del preview",
      reasoning: "pensado",
      at: null,
    },
  ]);
  // Neither half matches: associating [IMAGE] by position would put the thumbnail
  // under the wrong turn, so the file wins and the preview is discarded.
  stub.setSessionTranscript([
    { role: "user", text: "otra cosa", at: null, images: [IMAGE] },
    { role: "assistant", text: "respuesta del archivo", at: null },
  ]);
  stub.setLiveSessionIds([String(id)]);
  stub.resetTranscriptReads();

  await selectSession(summary(id));

  const transcript = sessionBuffer(String(id))?.transcript ?? [];
  assert.equal(stub.transcriptReadCount(), 1);
  assert.equal(transcript[0]?.text, "otra cosa");
  assert.deepEqual(transcript[0]?.images, [IMAGE]);
  assert.equal(transcript[1]?.text, "respuesta del archivo");
  assert.equal(transcript[1]?.reasoning, undefined, "an unattributed reasoning block is dropped");
});

test("a live send puts the images in the user bubble before the answer", async () => {
  const id = 503;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([String(id)]);
  stub.setSendPromptError(null);

  await selectSession(summary(id));
  await sendUserTurn(String(id), 9, "mira", [IMAGE], "mira\nImages: 1");

  const prompt = sessionBuffer(String(id))?.transcript[0];
  assert.equal(prompt?.role, "user");
  assert.equal(prompt?.text, "mira\nImages: 1");
  assert.deepEqual(prompt?.images, [IMAGE]);
});
