// The dialog owns the drafts even when the section that edits them is gone.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { createRenderer, nextTick, ref } from "vue";
import { compileScript, parse } from "vue/compiler-sfc";

const mocks = new Map([
  ["@/lib/i18n", `export const useI18n = () => ({
    locale: { value: 'en' }, setLocale: async () => {}, t: key => key,
  });`],
  ["@/lib/appearance", `export const useAppearance = () => ({ mode: { value: 'dark' }, setMode() {} });`],
  ["@/lib/notifications", `export const checkNotificationPermission = async () => 'prompt';`],
  ["@/lib/agent-profiles", `
    export const agentsConfigDirty = { value: false }, agentsConfigSaving = { value: false };
    export const discardAgentsChanges = () => {}, saveAgentsDraft = async () => {};
  `],
  ["@/lib/provider-models", `
    export const providerModels = globalThis.__nablaProviderModels;
    export const loadProviderModels = async () => providerModels.value;
  `],
  ["@/contracts/commands", `
    export const current = { webSearchInstance: 'initial', theme: 'dark', language: 'en' };
    export const getSettings = async () => ({ ...current });
    export const configFilePath = async () => '/test/settings.json', openConfigFile = async () => {};
    export const commandErrorMessage = e => e.message;
    let reject = true;
    export async function saveSettings(snapshot) {
      if (reject) { reject = false; throw new Error('write refused'); }
      return Object.assign(current, snapshot);
    }
  `],
]);
globalThis.__nablaProviderModels = ref([]);
registerHooks({
  resolve(id, ctx, next) {
    if (mocks.has(id)) return { url: "fixture:" + id, shortCircuit: true };
    if (id === "@/lib/preferences") id = new URL("../src/lib/preferences.ts", import.meta.url).href;
    if (id === "@/lib/compaction-model") {
      id = new URL("../src/lib/compaction-model.ts", import.meta.url).href;
    }
    return next(id, ctx);
  },
  load(url, ctx, next) {
    if (url.endsWith(".vue")) {
      const { descriptor } = parse(readFileSync(new URL(url), "utf8"), { filename: url });
      const { content } = compileScript(descriptor, { id: "settings", inlineTemplate: true });
      return { source: content, format: "module-typescript", shortCircuit: true };
    }
    if (url.startsWith("fixture:")) {
      return { source: mocks.get(url.slice(8))!, format: "module", shortCircuit: true };
    }
    return next(url, ctx);
  },
});

test("settings drafts survive a failed save, retry against fresh settings and reset on reopen", async (t) => {
  const { useSettingsForm } = await import("../src/components/settings/use-settings-form.ts");
  const { current } = await import("@/contracts/commands");
  const timers = new Set<() => void>();
  Object.assign(globalThis, { window: {
    setTimeout(fn) { timers.add(fn); return fn; },
    clearTimeout(fn) { timers.delete(fn); },
  } });
  let form;
  const app = createRenderer({
    createComment: () => ({}), insert() {}, remove() {}, parentNode: () => null, nextSibling: () => null,
  }).createApp({
    setup() {
      form = useSettingsForm();
      return () => null;
    },
  });
  app.mount({});
  t.after(() => {
    app.unmount();
    delete globalThis.window;
    assert.equal(timers.size, 0);
  });
  const open = async () => {
    form.openForm();
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(form.loading.value, false);
  };
  await open();
  assert.equal(form.webSearchInstanceDraft.value, "initial");
  form.webSearchInstanceDraft.value = "  edited  ";
  await form.handleSaveAll();
  assert.equal(form.error.value, "write refused");
  assert.equal(form.saving.value, false);
  assert.equal(form.hasUnsavedDrafts.value, true);
  assert.equal(current.webSearchInstance, "initial");
  current.provider = "changed elsewhere";
  await form.handleSaveAll();
  assert.equal(current.provider, "changed elsewhere");
  assert.equal(current.webSearchInstance, "edited");
  assert.equal(form.hasUnsavedDrafts.value, false);
  assert.equal(form.savedNotice.value, true);
  form.webSearchInstanceDraft.value = "discard me";
  form.handleDiscardAll();
  assert.equal(form.webSearchInstanceDraft.value, "edited");
  current.webSearchInstance = "updated";
  await open();
  assert.equal(form.webSearchInstanceDraft.value, "updated");
  assert.equal(form.savedNotice.value, false);
  const { contextOptions } = await import("@/lib/preferences");
  for (const key of Object.keys(contextOptions)) {
    assert.equal(contextOptions[key].value, false);
    const saving = form.setContextOption(key, true);
    assert.equal(contextOptions[key].value, false, "wait for confirmation");
    await saving;
    assert.equal(current[key], true);
    await open();
    assert.equal(contextOptions[key].value, true);
    await form.setContextOption(key, false);
  }
});

// Compile the actual section, including child controls, without starting Tauri or writing settings.
async function mountChatPreferences(t) {
  const { default: Chat } = await import("../src/components/settings/ChatPreferencesSection.vue");
  const requests: boolean[] = [];
  const saving = ref(false);
  const form = { saving, setNextPromptEnabled: (next: boolean) => requests.push(next),
    setContextOption: (_key: string, next: boolean) => requests.push(next) };
  const elements = [];
  const app = createRenderer({
    createElement(tag) {
      const element = { tag, children: [] };
      elements.push(element);
      return element;
    },
    insert(child, parent, anchor) {
      child.parent = parent;
      const at = anchor ? parent.children.indexOf(anchor) : parent.children.length;
      parent.children.splice(at, 0, child);
    },
    patchProp(el, key, _, value) { el[key] = value; },
    createComment: () => ({}), createText: () => ({}), setElementText() {},
    remove() {}, parentNode: el => el.parent,
    nextSibling(el) {
      const siblings = el.parent.children;
      return siblings[siblings.indexOf(el) + 1] ?? null;
    },
  }).createApp(Chat, { form });
  app.mount({ children: [] });
  t.after(() => app.unmount());
  const control = (key: string) => {
    const el = elements.find(el => el["aria-label"] === `settings.general.${key}`);
    assert.equal(el?.role, "switch", key);
    assert.equal(el.type, "button");
    return el;
  };
  return { control, elements, requests, saving };
}

test("AI suggestions use the chat switch in both states and wait for the settings owner", async t => {
  const { control, requests, saving } = await mountChatPreferences(t);
  const { nextPromptEnabled } = await import("@/lib/preferences");
  t.after(() => { nextPromptEnabled.value = false; });
  const suggestion = control("nextPrompt");
  const appearance = el => [el.class, el.children[0].class];
  assert.deepEqual(appearance(suggestion), appearance(control("showToolDetails")));
  suggestion.onClick();
  assert.deepEqual(requests, [true]);
  saving.value = true;
  await nextTick();
  assert.equal(suggestion.disabled, true);
  assert.equal(suggestion["aria-checked"], false);
  saving.value = false;
  nextPromptEnabled.value = true;
  await nextTick();
  assert.equal(suggestion.disabled, false);
  assert.equal(suggestion["aria-checked"], true);
  assert.deepEqual(appearance(suggestion), appearance(control("showReasoning")));
  suggestion.onClick();
  assert.deepEqual(requests, [true, false]);
});

test("the offline prediction switch is independent of paid follow-ups", async t => {
  const { control, requests } = await mountChatPreferences(t);
  const { predictiveTextEnabled, nextPromptEnabled } = await import("@/lib/preferences");
  const { current } = await import("@/contracts/commands");
  const before = nextPromptEnabled.value;
  t.after(() => { predictiveTextEnabled.value = true; });
  const toggle = control("predictiveText");
  assert.equal(toggle["aria-checked"], true);
  toggle.onClick();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(toggle["aria-checked"], false);
  assert.equal(current.predictiveText, false);
  assert.equal(nextPromptEnabled.value, before);
  assert.deepEqual(requests, []);
  toggle.onClick();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(current.predictiveText, true);
});

test("preventive compaction is a labelled switch and changes only its own preference", async t => {
  const { control, requests } = await mountChatPreferences(t);
  const compaction = control("preventiveCompaction");
  assert.equal(compaction["aria-checked"], false);
  compaction.onClick();
  await nextTick();
  assert.equal(compaction["aria-checked"], true);
  assert.deepEqual(requests, []);
  compaction.onClick();
  await nextTick();
  assert.equal(compaction["aria-checked"], false);
});

test("the compaction model selector offers the catalogue and persists the chosen pair", async t => {
  const { elements } = await mountChatPreferences(t);
  const { compactionModel } = await import("@/lib/preferences");
  const { providerModels } = await import("@/lib/provider-models");
  t.after(() => {
    compactionModel.value = null;
    providerModels.value = [];
  });
  compactionModel.value = null;
  providerModels.value = [{
    provider: "nan",
    name: "NaN",
    models: [{
      id: "fast", name: "Fast", contextWindow: 272000, maxTokens: null,
      inputCost: null, outputCost: null, modalities: ["text"], reasoning: true,
      enabled: true, hidden: false, source: "configured",
    }],
  }];
  await nextTick();

  const select = elements.find(el => el.tag === "select");
  assert.ok(select, "the chat preferences expose a compaction model select");
  assert.equal(select.value, "");
  const values = elements.filter(el => el.tag === "option").map(el => el.value);
  assert.ok(values.includes(""), "inherit is the default option");
  assert.ok(values.includes("nan/fast"), `catalogue pair is offered: ${values.join(", ")}`);

  select.onChange({ target: { value: "nan/fast" } });
  await nextTick();
  assert.equal(compactionModel.value, "nan/fast");
  assert.equal(select.value, "nan/fast");
});

test("the next-prompt model selector offers the Pi catalogue and persists the chosen pair", async t => {
  const { elements } = await mountChatPreferences(t);
  const { nextPromptModel } = await import("@/lib/preferences");
  const { providerModels } = await import("@/lib/provider-models");
  t.after(() => {
    nextPromptModel.value = null;
    providerModels.value = [];
  });
  nextPromptModel.value = null;
  providerModels.value = [
    {
      provider: "nan",
      name: "NaN",
      models: [{
        id: "flash", name: "Flash", contextWindow: 128000, maxTokens: null,
        inputCost: null, outputCost: null, modalities: ["text"], reasoning: false,
        enabled: true, hidden: false, source: "configured",
      }],
    },
    {
      provider: "acp:claude-code",
      name: "Claude Code",
      models: [{
        id: "opus", name: "Opus 5.6", contextWindow: null, maxTokens: null,
        inputCost: null, outputCost: null, modalities: ["text"], reasoning: null,
        enabled: true, hidden: false, source: "catalog",
      }],
    },
  ];
  await nextTick();

  const select = elements.find(
    el => el.tag === "select" && String(el.id ?? "").endsWith("-next-prompt-model"),
  );
  assert.ok(select, "the chat preferences expose a next-prompt model select");
  assert.equal(select.value, "");
  select.onChange({ target: { value: "nan/flash" } });
  await nextTick();
  assert.equal(nextPromptModel.value, "nan/flash");
  assert.equal(select.value, "nan/flash");
});
