import assert from "node:assert/strict";
import { test } from "node:test";
import {
  compactionModelGroups,
  compactionModelValues,
  formatContextWindow,
} from "../src/lib/compaction-model.ts";

test("compaction model options exclude ACP, disabled and hidden models", () => {
  const groups = compactionModelGroups([
    {
      provider: "nan",
      name: "NaN",
      models: [
        { id: "fast", name: "Fast", contextWindow: 272000, maxTokens: null, inputCost: null, outputCost: null, modalities: ["text"], reasoning: true, enabled: true, hidden: false, source: "configured" },
        { id: "hidden", name: "Hidden", contextWindow: 128000, maxTokens: null, inputCost: null, outputCost: null, modalities: ["text"], reasoning: false, enabled: true, hidden: true, source: "configured" },
        { id: "off", name: "Off", contextWindow: 128000, maxTokens: null, inputCost: null, outputCost: null, modalities: ["text"], reasoning: false, enabled: false, hidden: false, source: "configured" },
      ],
    },
    {
      provider: "openai",
      name: "",
      models: [
        { id: "big", name: "", contextWindow: 1000000, maxTokens: null, inputCost: null, outputCost: null, modalities: ["text"], reasoning: true, enabled: true, hidden: false, source: "catalog" },
      ],
    },
    {
      provider: "acp:antigravity",
      name: "Antigravity",
      models: [
        { id: "gemini", name: "Gemini", contextWindow: 1000000, maxTokens: null, inputCost: null, outputCost: null, modalities: ["text"], reasoning: true, enabled: true, hidden: false, source: "catalog" },
      ],
    },
  ]);
  assert.deepEqual(groups, [
    {
      provider: "nan",
      name: "NaN",
      options: [{ value: "nan/fast", label: "Fast · 272k" }],
    },
    {
      provider: "openai",
      name: "openai",
      options: [{ value: "openai/big", label: "big · 1M" }],
    },
  ]);
  assert.deepEqual([...compactionModelValues(groups)], ["nan/fast", "openai/big"]);
});

test("context window labels are compact and unknown windows stay omitted", () => {
  assert.equal(formatContextWindow(272000), "272k");
  assert.equal(formatContextWindow(1000000), "1M");
  assert.equal(formatContextWindow(1500000), "1.5M");
  assert.equal(formatContextWindow(512), "512");
  assert.equal(formatContextWindow(null), "");
  assert.equal(formatContextWindow(0), "");
});
