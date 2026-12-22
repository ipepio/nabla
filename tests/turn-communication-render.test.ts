// Exercise the real TurnGroup and ToolSummary templates. Stub only leaves that
// would pull in desktop state; their input and their position are what matters.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { h } from "vue";
import { renderToString } from "vue/server-renderer";
import { compileScript, parse } from "vue/compiler-sfc";
import { deriveTurnGroups } from "../src/components/chat/turn-groups.ts";

globalThis.__turnLeaf = (name, props) => h("span", { class: name }, props.text);
registerHooks({
  resolve(id, ctx, next) {
    if (id === "./turn-sections") return next("./turn-sections.ts", ctx);
    if (id === "@/components/tasks/chat-proposal") return next("../tasks/chat-proposal.ts", ctx);
    if (id.endsWith("/ToolSummary.vue")) return next("./ToolSummary.vue", ctx);
    if (id.startsWith("@/") || id === "@lucide/vue") return { url: `stub:${id}`, shortCircuit: true };
    return next(id, ctx);
  },
  load(url, ctx, next) {
    if (url.startsWith("stub:")) {
      const source = `export const t = k => k, Button = () => null, WrenchIcon = () => null, ChevronRightIcon = () => null;
        export default props => globalThis.__turnLeaf(${JSON.stringify(url.split("/").at(-1))}, props);`;
      return { format: "module", source, shortCircuit: true };
    }
    if (url.endsWith(".vue")) {
      const { descriptor } = parse(readFileSync(new URL(url), "utf8"), { filename: url });
      const { content } = compileScript(descriptor, { id: "turn", inlineTemplate: true });
      return { format: "module-typescript", source: content, shortCircuit: true };
    }
    return next(url, ctx);
  },
});

test("progress and answer stay outside collapsed tool markup; no duplicate text or empty disclosure", async () => {
  const { default: TurnGroup } = await import("../src/components/chat/TurnGroup.vue");
  const [turn] = deriveTurnGroups([
    { role: "user", id: "u", text: "QUESTION" },
    { role: "assistant", id: "a", text: "PROGRESS", reasoning: "THINK" },
    { role: "assistant", id: "b", text: "ANSWER" },
  ], [{ turnId: "u", stepId: "a", toolName: "bash", state: "error" }], null);
  const render = (showReasoning: boolean) => renderToString(h(TurnGroup, { ...turn, turnId: "u", showReasoning }));
  const html = await render(true);
  assert.match(html, /QUESTION.*PROGRESS.*aria-expanded="false".*chat.tools.failures.*nabla-disclosure.*THINK.*ANSWER/s);
  assert.equal(html.match(/PROGRESS/g)?.length, 1);
  assert.equal(html.match(/ANSWER/g)?.length, 1);
  assert.equal(html.match(/aria-expanded/g)?.length, 1);
  const hidden = await render(false);
  assert.doesNotMatch(hidden, /THINK/);
  assert.match(hidden, /PROGRESS.*nabla-disclosure.*ANSWER/s);
});

test("only a settled normal chat replaces the model's task block with a review card", async () => {
  const { default: TurnGroup } = await import("../src/components/chat/TurnGroup.vue");
  const text = 'Review this.\n```nabla-task\n{"name":"Report","instructions":"Draft the report"}\n```';
  const [turn] = deriveTurnGroups([
    { role: "user", id: "u", text: "Schedule a report" },
    { role: "assistant", id: "a", text },
  ], [], null);
  const render = (taskWorkspace, live = false) => renderToString(h(TurnGroup, {
    ...turn, turnId: "u", showReasoning: false, taskWorkspace, live,
  }));
  const html = await render({ id: 8 });
  assert.match(html, /Review this\..*TaskChatOffer\.vue/s);
  assert.doesNotMatch(html, /```nabla-task/);
  assert.doesNotMatch(await render(null), /TaskChatOffer\.vue/);
  assert.doesNotMatch(await render({ id: 8 }, true), /TaskChatOffer\.vue/);
});
