// An image-bearing session preview stores only a marker; the base64 lives in
// pi's JSONL file. Reopening has to reattach those images without ever guessing
// which turn they belong to. These cases pin the matching rule directly.
import { test } from "node:test";
import assert from "node:assert/strict";

import {
  hydratePreviewWithTranscript,
  previewNeedsHydration,
} from "../src/lib/preview-hydration.ts";
import type { PreviewMessage, TranscriptMessage } from "../src/contracts/types.ts";

const IMAGE = { mimeType: "image/png", data: "AAAA" };

function preview(
  role: PreviewMessage["role"],
  text: string,
  options: { hasImages?: boolean; reasoning?: string } = {},
): PreviewMessage {
  return {
    role,
    text,
    reasoning: options.reasoning ?? null,
    at: null,
    ...(options.hasImages === true ? { hasImages: true } : {}),
  };
}

function history(
  role: TranscriptMessage["role"],
  text: string,
  images?: TranscriptMessage["images"],
): TranscriptMessage {
  return { role, text, at: null, ...(images === undefined ? {} : { images }) };
}

test("only a marked snapshot needs a file read", () => {
  assert.equal(previewNeedsHydration([preview("user", "hola")]), false);
  assert.equal(
    previewNeedsHydration([preview("user", "mira\nImages: 1", { hasImages: true })]),
    true,
  );
});

test("images come from the matching file turn and the snapshot keeps its text", () => {
  const hydrated = hydratePreviewWithTranscript(
    [
      preview("user", "mira\nImages: 1", { hasImages: true }),
      preview("assistant", "listo", { reasoning: "pensado" }),
    ],
    [
      history("user", "mira", [IMAGE]),
      history("tool", "read x"),
      history("assistant", "listo"),
    ],
  );

  assert.deepEqual(hydrated, [
    {
      role: "user",
      text: "mira\nImages: 1",
      reasoning: null,
      at: null,
      images: [IMAGE],
    },
    { role: "assistant", text: "listo", reasoning: "pensado", at: null },
  ]);
});

test("an image-only turn matches an empty file text without gaining one", () => {
  const hydrated = hydratePreviewWithTranscript(
    [preview("user", "Images: 1", { hasImages: true })],
    [history("user", "", [IMAGE])],
  );
  assert.deepEqual(hydrated?.[0]?.images, [IMAGE]);
  assert.equal(hydrated?.[0]?.text, "Images: 1");
});

test("a mismatched turn refuses to attach images by position", () => {
  assert.equal(
    hydratePreviewWithTranscript(
      [
        preview("user", "mira\nImages: 1", { hasImages: true }),
        preview("assistant", "respuesta del preview", { reasoning: "pensado" }),
      ],
      [
        history("user", "otra cosa", [IMAGE]),
        history("assistant", "respuesta del archivo"),
      ],
    ),
    null,
  );
});

test("an image label must agree with the file's image count", () => {
  assert.equal(
    hydratePreviewWithTranscript(
      [preview("user", "Images: 2", { hasImages: true })],
      [history("user", "", [IMAGE])],
    ),
    null,
  );
  assert.equal(
    hydratePreviewWithTranscript(
      [preview("user", "mira\nImágenes: 1", { hasImages: true })],
      [history("user", "mira", [IMAGE])],
    )?.length,
    1,
  );
});

test("image presence has to agree on both sides", () => {
  // The snapshot marks images but the file turn has none: no reliable source.
  assert.equal(
    hydratePreviewWithTranscript(
      [preview("user", "mira\nImages: 1", { hasImages: true })],
      [history("user", "mira")],
    ),
    null,
  );
  // The file turn has images but the snapshot does not mark them: not a match.
  assert.equal(
    hydratePreviewWithTranscript(
      [preview("user", "mira")],
      [history("user", "mira", [IMAGE])],
    ),
    null,
  );
});
