import { test } from "node:test";
import assert from "node:assert/strict";
import { renderToString } from "vue/server-renderer";
import { h } from "vue";
import { registerHooks } from "node:module";
import { readFileSync } from "node:fs";
import { compileScript, parse } from "vue/compiler-sfc";
import { adminCommand } from "../src/components/chat/admin-command.ts";
import { nativeAuthStyles } from "../scripts/auth-theme.mjs";
import { renderPkgbuild } from "../scripts/build-arch-package.mjs";

const question = { method: "confirm", title: "Nabla — Administrator authorization", message: "sudo -- /usr/bin/example /tmp/file", options: [] };

test("only a plain one-command confirmation gets the approval presentation", () => {
  assert.equal(adminCommand(question), question.message);
  for (const change of [{ method: "input" }, { title: "Other" }, { message: "sudo example\nmore" },
    { message: "enter credentials" }, { options: ["Yes"] }]) {
    assert.equal(adminCommand({ ...question, ...change }), null);
  }
});

test('host-issued chat approvals show the exact operation, never an editable request', () => {
  const local = { ...question,method:'local_admin',message:'/usr/bin/resolvectl flush-caches' };
  assert.equal(adminCommand(local),local.message);
  assert.equal(adminCommand({...local,method:'confirm'}),null);
  assert.equal(adminCommand({...local,options:['A','B']}),null);
});

test("native authentication palettes use existing tokens, not arbitrary resource directives", () => {
  const dark = nativeAuthStyles("dark", { VITE_COLOR_PRIMARY: "#123456" });
  const light = nativeAuthStyles("light", { VITE_COLOR_LIGHT_PRIMARY: "#123456\n*other: 1" });
  assert.match(dark.gtk, /#123456/);
  assert.match(dark.askpass, /#123456/);
  assert.doesNotMatch(light.askpass + light.gtk, /other: 1/);
  assert.notEqual(light.askpass, dark.askpass);
  for (const theme of [light, dark]) {
    assert.doesNotMatch(theme.askpass, /grabKeyboard|grabPointer|grabServer|Dialog.label|\.translations/);
    assert.match(theme.askpass, /sudo/i);
    assert.match(theme.gtk, /Adwaita/);
    // GtkDialog is itself a dialog.background node, not a child of window.
    assert.match(theme.gtk, /^dialog\.background[, ]/m);
    assert.match(theme.gtk, /^dialog entry:focus /m);
    assert.match(theme.gtk, /^dialog button\.default,/m);
    assert.doesNotMatch(theme.native, /@import|\bentry\b/);
  }
  const build = renderPkgbuild("0.4.15");
  for (const mode of ["dark", "light"]) {
    assert.ok(build.includes(`askpass-${mode}.ad`));
    assert.ok(build.includes(`dialog-${mode}.css`));
  }
});

globalThis.__authH = h;
registerHooks({
  resolve(id, ctx, next) {
    if (id === "./admin-command") return next("./admin-command.ts", ctx);
    if (id.startsWith("@/") || id === "@lucide/vue") return { url: `stub:${id}`, shortCircuit: true };
    return next(id, ctx);
  },
  load(url, ctx, next) {
    if (url.startsWith("stub:")) return {
      format: "module", shortCircuit: true,
      source: `export const t = key => key, ShieldCheckIcon = () => null, LockKeyholeIcon = () => null,
        CheckIcon = () => null, MessageCircleQuestionIcon = () => null, ArrowUpIcon = () => null,
        Input = () => null, COMPOSER_MIN_WIDTH = 300,
        Button = (props, {slots}) => globalThis.__authH('button', props, slots.default?.());`,
    };
    if (url.endsWith(".vue")) {
      const { descriptor } = parse(readFileSync(new URL(url), "utf8"), { filename: url });
      const { content } = compileScript(descriptor, { id: "approval", inlineTemplate: true });
      return { format: "module-typescript", source: content, shortCircuit: true };
    }
    return next(url, ctx);
  },
});

test("Nabla offers consent, not a credential field; the command is literal and cancel comes first", async () => {
  const { default: Approval } = await import("../src/components/chat/AdminApproval.vue");
  const render = (busy: boolean) => renderToString(h(Approval, {
    command: "sudo example <untrusted>", busy, total: 1, position: 1,
  }));
  const html = await render(false);
  assert.match(html, /sudo example &lt;untrusted&gt;/);
  assert.doesNotMatch(html, /<input|<textarea|autofocus|<untrusted>/);
  assert.match(html, /common.cancel.*chat.admin.allow/s);
  assert.equal(((await render(true)).match(/ disabled/g) ?? []).length, 2);
});

test('only conversational selects offer a write-in and display the submitted text in history', async () => {
  const {default:Prompt}=await import('../src/components/chat/QuestionPrompt.vue');
  const {default:Card}=await import('../src/components/chat/QuestionCard.vue');
  const q={id:'q',method:'select',title:'Choose',options:['A','B'],message:null,placeholder:null,allowCustom:true};
  const render = change => renderToString(h(Prompt,{question:{...q,...change},busy:false,position:1,total:1,modelValue:'',maxWidth:700}));
  assert.match(await render({}),/chat.question.other/);
  assert.doesNotMatch(await render({allowCustom:false}),/chat.question.other/);
  assert.doesNotMatch(await render({method:'confirm',options:[]}),/chat.question.other/);
  assert.doesNotMatch(await render({id:'acp-perm-1'}),/chat.question.other/);
  const settled=await renderToString(h(Card,{question:{...q,answer:{value:'My own <answer>'}}}));
  assert.match(settled,/My own &lt;answer&gt;/);
});

test("the composer owns the only live action and the transcript records approval, not command success", async () => {
  const { default: Prompt } = await import("../src/components/chat/QuestionPrompt.vue");
  const { default: Card } = await import("../src/components/chat/QuestionCard.vue");
  const props = { question, busy: false, position: 1, total: 1, modelValue: "", maxWidth: 700 };
  const pending = await renderToString(h(Prompt, props));
  assert.match(pending, /chat.admin.allow/);
  assert.doesNotMatch(pending, /listbox|<input/);
  const log = await renderToString(h(Card, { question }));
  assert.match(log, /chat.admin.pending/);
  assert.doesNotMatch(log, /<button|<input/);
  for (const confirmed of [true, false]) {
    const settled = await renderToString(h(Card, { question: { ...question, answer: { confirmed } } }));
    assert.match(settled, confirmed ? /chat.admin.approved/ : /chat.admin.cancelled/);
    assert.ok(settled.includes(question.message));
  }
  const ordinary = await renderToString(h(Prompt, { ...props, question: { ...question, title: "Other" } }));
  assert.match(ordinary, /listbox/);
  assert.doesNotMatch(ordinary, /chat.admin.allow/);
});
