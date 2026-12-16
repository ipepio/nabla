// The reasoning capability of a configured model is edited as a draft and saved
// by hand. `null` means pi's file has no declaration: the switch shows it off,
// but an untouched `null` must stay `null` instead of becoming an explicit
// `false`. Catalogue rows are never writable, and discovery passes through what
// the endpoint declared (absent -> null).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";
import { createRenderer, nextTick } from "vue";
import { compileScript, parse } from "vue/compiler-sfc";
import ts from "typescript";

const editorUrl = new URL(
  "../src/components/settings/ProviderModelsEditor.vue",
  import.meta.url,
);
const switchUrl = new URL(
  "../src/components/settings/SettingsSwitch.vue",
  import.meta.url,
);

const mocks = new Map([
  [
    "@/lib/i18n",
    `export const useI18n = () => ({
      t: (key, params) =>
        params && typeof params.model === "string" ? key + "|" + params.model : key,
    });`,
  ],
  [
    "@/lib/provider-models",
    `export const providerModelsError = { value: null };
     export const loadProviderModels = async () => globalThis.__reasoningTest.list;`,
  ],
  [
    "@/contracts/commands",
    `export const commandErrorMessage = error => error?.message ?? String(error);
     export const updateProviderModel = async draft => {
       const state = globalThis.__reasoningTest;
       state.updateCalls.push(draft);
       const provider = state.list.find(item => item.provider === draft.provider);
       if (!provider) return draft;
       let model = provider.models.find(item => item.id === draft.id);
       if (!model) {
         model = { ...draft, hidden: false, source: "configured" };
         provider.models.push(model);
       }
       Object.assign(model, draft, {
         source: model.source ?? "configured",
         hidden: model.hidden ?? false,
       });
       return model;
     };
     export const discoverProviderModels = async () => {
       globalThis.__reasoningTest.discoverCalls += 1;
       return globalThis.__reasoningTest.discovered;
     };
     export const removeProviderModel = async () => true;
     export const setModelHidden = async () => false;`,
  ],
  [
    "ui",
    `import { h } from "vue";
     const wrap = tag => ({
       inheritAttrs: true,
       setup(_, { attrs, slots }) {
         return () => h(tag, attrs, slots.default?.());
       },
     });
     export const Alert = wrap("div");
     export const AlertDescription = wrap("div");
     export const Dialog = wrap("div");
     export const DialogClose = wrap("div");
     export const DialogContent = wrap("div");
     export const DialogDescription = wrap("div");
     export const DialogFooter = wrap("div");
     export const DialogHeader = wrap("div");
     export const DialogTitle = wrap("div");
     export const Button = {
       inheritAttrs: true,
       props: { disabled: Boolean },
       setup(props, { attrs, slots }) {
         return () =>
           h("button", { ...attrs, disabled: props.disabled }, slots.default?.());
       },
     };
     export const Input = {
       inheritAttrs: true,
       props: {
         id: String,
         modelValue: [String, Number],
         disabled: Boolean,
         type: String,
         placeholder: String,
       },
       emits: ["update:modelValue"],
       setup(props, { attrs, emit }) {
         return () =>
           h("input", {
             ...attrs,
             id: props.id,
             disabled: props.disabled,
             type: props.type,
             placeholder: props.placeholder,
             value: props.modelValue,
             onInput: event => emit("update:modelValue", event.target.value),
           });
       },
     };`,
  ],
]);

registerHooks({
  resolve(specifier, context, next) {
    if (specifier.startsWith("@/components/ui/")) {
      return { url: "mock:ui", shortCircuit: true };
    }
    if (specifier === "vue" && context.parentURL?.startsWith("mock:")) {
      return next(specifier, { ...context, parentURL: import.meta.url });
    }
    if (mocks.has(specifier)) {
      return { url: "mock:" + specifier, shortCircuit: true };
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url === editorUrl.href || url === switchUrl.href) {
      const filename = fileURLToPath(url);
      const { descriptor } = parse(readFileSync(filename, "utf8"), { filename });
      const { content } = compileScript(descriptor, {
        id: "provider-models-reasoning",
        inlineTemplate: true,
      });
      return {
        source: ts.transpileModule(content, {
          compilerOptions: {
            module: ts.ModuleKind.ESNext,
            target: ts.ScriptTarget.ESNext,
          },
        }).outputText,
        format: "module",
        shortCircuit: true,
      };
    }
    if (url.startsWith("mock:")) {
      return {
        source: mocks.get(url.slice(5)),
        format: "module",
        shortCircuit: true,
      };
    }
    return next(url, context);
  },
});

const { default: ProviderModelsEditor } = await import(editorUrl.href);

function renderer(elements) {
  return {
    createElement(tag) {
      const element = {
        tag,
        children: [],
        addEventListener() {},
        removeEventListener() {},
      };
      elements.push(element);
      return element;
    },
    insert(child, parent, anchor) {
      child.parent = parent;
      const at = anchor
        ? parent.children.indexOf(anchor)
        : parent.children.length;
      parent.children.splice(at, 0, child);
    },
    patchProp(el, key, _previous, next) {
      el[key] = next;
    },
    createComment: () => ({ comment: true }),
    createText(text) {
      const node = { text };
      elements.push(node);
      return node;
    },
    setText(node, text) {
      node.text = text;
    },
    setElementText(el, text) {
      el.text = text;
    },
    remove(child) {
      const parent = child.parent;
      if (!parent) return;
      const at = parent.children.indexOf(child);
      if (at !== -1) parent.children.splice(at, 1);
      child.parent = null;
    },
    parentNode: el => el.parent ?? null,
    nextSibling(el) {
      const siblings = el.parent?.children ?? [];
      return siblings[siblings.indexOf(el) + 1] ?? null;
    },
  };
}

async function flush() {
  await new Promise(resolve => setImmediate(resolve));
  await nextTick();
  await new Promise(resolve => setImmediate(resolve));
  await nextTick();
}

async function mountEditor(models, discovered = []) {
  globalThis.__reasoningTest = {
    list: [{ provider: "acme", name: "Acme", models }],
    updateCalls: [],
    discovered,
    discoverCalls: 0,
  };
  const elements = [];
  const app = createRenderer(renderer(elements)).createApp(
    ProviderModelsEditor,
    { provider: { id: "acme", name: "Acme" } },
  );
  app.mount({ children: [] });
  await flush();
  return { elements, app };
}

function label(elements, key, model) {
  const wanted = model === undefined ? key : `${key}|${model}`;
  return elements.find(element => element["aria-label"] === wanted);
}

function textOf(node) {
  if (typeof node === "string") return node;
  if (!node) return "";
  if (node.text) return node.text;
  if (Array.isArray(node.children)) return node.children.map(textOf).join("");
  return "";
}

function button(elements, needle) {
  return elements.find(
    element => element.tag === "button" && textOf(element).includes(needle),
  );
}

function click(element) {
  assert.equal(typeof element?.onClick, "function");
  element.onClick();
}

const baseModel = {
  contextWindow: null,
  maxTokens: null,
  inputCost: null,
  outputCost: null,
  modalities: ["text"],
  enabled: true,
  hidden: false,
  source: "configured",
};

test("configured reasoning distinguishes unset null from explicit false and true", async t => {
  const { elements, app } = await mountEditor([
    { ...baseModel, id: "m-null", name: "Unset", reasoning: null },
    { ...baseModel, id: "m-false", name: "Explicit no", reasoning: false },
    { ...baseModel, id: "m-true", name: "Explicit yes", reasoning: true },
    { ...baseModel, id: "c-true", name: "Catalogue", reasoning: true, source: "catalog" },
  ]);
  t.after(() => app.unmount());

  const reasoningKey = "settings.providers.modelsEditor.reasoningFor";
  assert.equal(label(elements, reasoningKey, "m-null")?.["aria-checked"], false);
  assert.equal(label(elements, reasoningKey, "m-false")?.["aria-checked"], false);
  assert.equal(label(elements, reasoningKey, "m-true")?.["aria-checked"], true);
  assert.equal(label(elements, reasoningKey, "c-true"), undefined);
  assert.ok(
    elements.some(el => el.id === "model-setting-acme-m-null-reasoning-hint"),
  );
  assert.ok(
    !elements.some(el => el.id === "model-setting-acme-c-true-reasoning-hint"),
  );

  for (let index = 0; index < 3; index += 1) {
    click(
      elements.filter(
        el =>
          el.tag === "button" &&
          textOf(el) === "settings.providers.modelsEditor.save",
      )[index],
    );
    await flush();
  }
  assert.deepEqual(
    globalThis.__reasoningTest.updateCalls.map(draft => [
      draft.id,
      draft.reasoning,
    ]),
    [
      ["m-null", null],
      ["m-false", false],
      ["m-true", true],
    ],
  );
});

test("flipping the reasoning switch writes only on save and keeps explicit false", async t => {
  const { elements, app } = await mountEditor([
    { ...baseModel, id: "m-null", name: "Unset", reasoning: null },
  ]);
  t.after(() => app.unmount());
  const reasoningKey = "settings.providers.modelsEditor.reasoningFor";

  click(label(elements, reasoningKey, "m-null"));
  await nextTick();
  assert.equal(
    label(elements, reasoningKey, "m-null")?.["aria-checked"],
    true,
  );
  assert.equal(globalThis.__reasoningTest.updateCalls.length, 0);

  click(button(elements, "settings.providers.modelsEditor.save"));
  await flush();
  assert.equal(globalThis.__reasoningTest.updateCalls[0]?.reasoning, true);

  click(label(elements, reasoningKey, "m-null"));
  await nextTick();
  assert.equal(
    label(elements, reasoningKey, "m-null")?.["aria-checked"],
    false,
  );
  click(button(elements, "settings.providers.modelsEditor.save"));
  await flush();
  assert.equal(globalThis.__reasoningTest.updateCalls[1]?.reasoning, false);

  click(button(elements, "settings.providers.modelsEditor.save"));
  await flush();
  assert.equal(
    globalThis.__reasoningTest.updateCalls[2]?.reasoning,
    false,
    "an untouched explicit false stays false",
  );
});

test("discovered models pass reasoning through and default an absent declaration to null", async t => {
  const { elements, app } = await mountEditor([], [
    { id: "d-none", name: "Absent" },
    { id: "d-true", name: "Supports it", reasoning: true, reasoningEffortLevels: ["low", "high"] },
    { id: "d-false", name: "Does not", reasoning: false },
  ]);
  t.after(() => app.unmount());

  click(button(elements, "settings.providers.modelsEditor.discovery.discover"));
  await flush();
  click(button(elements, "settings.providers.modelsEditor.discovery.add"));
  await flush();

  assert.deepEqual(
    Object.fromEntries(
      globalThis.__reasoningTest.updateCalls.map(draft => [
        draft.id,
        draft.reasoning,
      ]),
    ),
    { "d-none": null, "d-true": true, "d-false": false },
  );
  assert.deepEqual(globalThis.__reasoningTest.updateCalls[1].reasoningEffortLevels, ["low", "high"]);
});

test("discovery does not edit existing models; opting in imports only the matching effort levels", async t => {
  const { elements, app } = await mountEditor([
    { ...baseModel, id: "existing", name: "Local name", reasoning: null },
  ], [
    { id: "existing", name: "Remote", reasoning: true, reasoningEffortLevels: ["none", "low", "max"] },
    { id: "another", name: "Other", reasoning: true, reasoningEffortLevels: ["high"] },
  ]);
  t.after(() => app.unmount());
  click(button(elements, "settings.providers.modelsEditor.discovery.discover"));
  await flush();
  const toggle = label(elements, "settings.providers.modelsEditor.reasoningFor", "existing");
  assert.equal(toggle["aria-checked"], false);
  assert.equal(globalThis.__reasoningTest.updateCalls.length, 0);
  click(toggle);
  await nextTick();
  click(button(elements, "settings.providers.modelsEditor.save"));
  await flush();
  const [draft] = globalThis.__reasoningTest.updateCalls;
  assert.equal(draft.name, "Local name");
  assert.equal(draft.reasoning, true);
  assert.deepEqual(draft.reasoningEffortLevels, ["none", "low", "max"]);
});
