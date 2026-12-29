// Exercise the real panel setup, not just the store: the old panel showed A's
// pending submission over B even though the store routed every frame correctly.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { createRenderer, nextTick, reactive } from "vue";
import { compileScript, parse } from "vue/compiler-sfc";
import ts from "typescript";

const panelUrl = new URL("../src/components/ChatPanel.vue", import.meta.url);
const commands = new URL("./support/commands-stub.ts", import.meta.url);
const mocks = new Map([
  ["@/lib/notifications", "export const sendAppNotification=()=>{}"],
  ["@/lib/appearance", "export const useAppearance=()=>({setMode(){}})"],
  ["@/lib/session-model", "export const sessionModelStore={refresh(){},entry(){return null}}"],
  ["@/lib/provider-models", "export const providerModels={value:[]},providerModelsError={value:null},loadProviderModels=()=>{}"],
  ["commands", `export * from '${commands.href}';
    export const mcpEndpoint=async()=>null, getSettings=async()=>({queueMessages:true}),
      suggestNextPrompt=null, answerUiRequest=null, pickAnyFiles=null, readFileAttachment=null,
      sessionStatus=null, stopSession=null;`],
]);
function moduleSource(source: string) {
  return { source, format: "module", shortCircuit: true };
}
registerHooks({
  resolve(specifier, context, next) {
    if (specifier.endsWith("/contracts/commands")) specifier = "commands";
    if (mocks.has(specifier) || specifier.startsWith("@/components/ui/")) {
      return { url: "mock:" + specifier, shortCircuit: true };
    }
    if (specifier.startsWith("@/")) specifier = new URL("../src/" + specifier.slice(2), import.meta.url).href;
    if (specifier.startsWith("file:") || specifier.startsWith(".")) {
      const target = new URL(specifier + ".ts", context.parentURL);
      if (existsSync(target)) specifier = target.href;
    }
    const result = next(specifier, context);
    return result.url.endsWith(".json") ? { ...result, importAttributes: { type: "json" } } : result;
  },
  load(url, context, next) {
    if (url === panelUrl.href) {
      const { descriptor } = parse(readFileSync(panelUrl, "utf8"));
      const { content } = compileScript(descriptor, { id: "chat" });
      return moduleSource(ts.transpileModule(content, {
        compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ESNext },
      }).outputText);
    }
    if (url.endsWith(".vue")) return moduleSource("export default {}");
    if (url.startsWith("mock:")) return moduleSource(mocks.get(url.slice(5)) ??
      "export const Alert={}, AlertDescription={}, Button={}, ScrollArea={}");
    return next(url, context);
  },
});
const { default: ChatPanel } = await import(panelUrl.href);
const stub = await import("./support/commands-stub.ts");
const store = await import("../src/lib/session-store.ts");

// A renderer with no DOM, just the component lifetime and reactivity.
function mountPanel(workspaceId: number) {
  const data = new Map<string, string>();
  Object.assign(globalThis, { window: {
    setTimeout, clearTimeout, setInterval, clearInterval, addEventListener() {}, removeEventListener() {},
    localStorage: {
      getItem: (key: string) => data.get(key), removeItem: (key: string) => data.delete(key),
      setItem: (key: string, value: string) => data.set(key, value),
    },
  } });
  const props = reactive({ workspace: { id: workspaceId } });
  let panel;
  const app = createRenderer({
    createComment: () => ({}), insert() {}, remove() {}, parentNode: () => null, nextSibling: () => null,
  }).createApp({
    setup() {
      panel = ChatPanel.setup(props, { emit() {}, expose() {} });
      return () => null;
    },
  });
  app.mount({});
  return { panel, props, data, unmount: () => app.unmount() };
}

test('workspace lookup and running turns never paint the new-session welcome', async t => {
  store.clearSession();
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds(['88001','88002']);
  await store.selectSession({id:88001,workspaceId:81,title:'Previous'});
  const {panel,props,unmount}=mountPanel(81);
  t.after(unmount);
  props.workspace.id=82;
  props.openingWorkspaceId=82;
  await nextTick();
  assert.equal(panel.isEmptyState.value,false,'workspace index is still resolving');
  assert.equal(panel.currentSession.value,null,'do not borrow the previous chat');
  assert.equal(panel.sessionHeading.value,null);
  props.openingWorkspaceId=null;
  assert.equal(panel.isEmptyState.value,true,'an actually empty workspace still offers a new chat');
  stub.emitAgentEvent('88002',{type:'agent_start'});
  await store.selectSession({id:88002,workspaceId:82,title:'Live'});
  assert.equal(panel.agentWorking.value,true);
  assert.equal(panel.isEmptyState.value,false,'the agent is active before its first text delta');
  stub.emitAgentEvent('88002',{type:'agent_end',messages:[]});
});

test('a pending lookup cannot overwrite a draft or send a document to a different workspace', async t => {
  const {pendingDocumentAgentRequest}=await import('../src/lib/agent-selection.ts');
  store.clearSession();
  stub.resetSentPrompts();
  const {panel,props,unmount}=mountPanel(85);
  t.after(unmount);
  props.openingWorkspaceId=85;
  panel.prompt.value='Personal draft';
  pendingDocumentAgentRequest.value={id:1,mode:'send',prompt:'Document excerpt'};
  await nextTick();
  assert.equal(panel.prompt.value,'Personal draft');
  props.workspace.id=86;
  props.openingWorkspaceId=null;
  await nextTick();
  assert.deepEqual(stub.sentPrompts(),[]);
  assert.equal(pendingDocumentAgentRequest.value,null);
});

test('a clicked chat and a cached live chat bind before slow workspace bookkeeping', async t => {
  const { createWorkspaceSelection }=await import('../src/components/sidebar/workspace-selection.ts');
  const {panel,props,unmount}=mountPanel(91);
  t.after(unmount);
  const slow=Promise.withResolvers<void>();
  const live={id:99002,workspaceId:92,title:'Live'};
  const newer={id:99003,workspaceId:92,title:'Idle'};
  const other={id:99001,workspaceId:91,title:'Other'};
  stub.setLiveSessionIds(['99001','99002']);
  stub.setSessionPreview(null);stub.setSessionTranscript([]);
  await store.selectSession(other);
  const loads:number[]=[];
  const nav=createWorkspaceSelection({
    current:()=>props.workspace.id,
    focus:async w=>{props.workspace.id=w.id;await slow.promise;},
    rows:id=>id===92?[newer,live]:[],
    request:id=>loads.push(id),
  });
  nav.open({id:92},live);
  assert.equal(panel.currentSession.value?.sessionId,'99002');
  nav.open({id:91},other);
  assert.equal(panel.currentSession.value?.sessionId,'99001');
  nav.open({id:92});
  assert.equal(panel.currentSession.value?.sessionId,'99002','prefer the cached live row');
  assert.deepEqual(loads,[]);
  nav.open({id:93});
  assert.equal(nav.openingWorkspaceId.value,93);
  nav.open({id:94});
  nav.loaded(93,[{id:99005,workspaceId:93}]);
  assert.equal(nav.openingWorkspaceId.value,94,'stale response cannot clear a newer selection');
  nav.open({id:91},other);
  nav.loaded(94,[{id:99006,workspaceId:94}]);
  slow.resolve();await nextTick();
  assert.equal(panel.currentSession.value?.sessionId,'99001','late results never steal selection');
  assert.equal(nav.openingWorkspaceId.value,null);
  nav.open({id:95});nav.loaded(95,[]);
  assert.equal(nav.openingWorkspaceId.value,null);
  assert.equal(panel.isEmptyState.value,true);
  assert.deepEqual(loads,[93,94,95]);
});

test('a cold workspace prefers a live session and respects collapse or a later explicit choice', async t => {
  const {createWorkspaceSelection}=await import('../src/components/sidebar/workspace-selection.ts');
  const {panel,props,unmount}=mountPanel(101);
  t.after(unmount);
  const first={id:10101,workspaceId:101,title:'Source'};
  const recent={id:10201,workspaceId:102,title:'Newest'};
  const running={id:10202,workspaceId:102,title:'Active'};
  stub.setLiveSessionIds(['10101','10202']);
  stub.setSessionPreview(null);stub.setSessionTranscript([]);
  await store.selectSession(first);
  const nav=createWorkspaceSelection({
    current:()=>props.workspace.id,
    focus:w=>{props.workspace.id=w.id;}, rows:()=>[], request:()=>{},
  });
  nav.open({id:102});
  nav.cancel();
  nav.loaded(102,[recent,running]);
  assert.equal(store.activeSession.value?.sessionId,'10101');
  nav.open({id:102});
  nav.loaded(102,null);
  assert.equal(nav.openingWorkspaceId.value,102, 'a failed index is not an empty workspace');
  nav.loaded(102,[recent,running]);
  assert.equal(panel.currentSession.value?.sessionId,'10202');
  assert.equal(nav.openingWorkspaceId.value,null);
  nav.open({id:101});
  nav.open({id:102},running);
  nav.loaded(101,[first]);
  assert.equal(panel.currentSession.value?.sessionId,'10202');
});

test("a pending Pi prompt neither populates nor blocks another chat", async (t) => {
  stub.setLiveSessionIds(["4", "1828"]);
  const first = Promise.withResolvers<void>();
  const second = Promise.withResolvers<void>();
  stub.setSendPromptHandler((_, id) => id === 4 ? first.promise : second.promise);
  await store.selectSession({ id: 4, workspaceId: 3 });
  const { panel, props, data, unmount } = mountPanel(3);
  t.after(unmount);
  data.set("nabla.draft.1828", "draft B");
  panel.prompt.value = "prompt A";
  await nextTick();
  const a = panel.handleSend();
  await nextTick();
  assert.equal(panel.agentWorking.value, true);
  stub.emitAgentEvent("4", { type: "other", kind: "compaction_start" });
  assert.match(panel.liveActivityLabel.value, /Compact/);
  props.workspace.id = 4;
  await store.selectSession({ id: 1828, workspaceId: 4 });
  await nextTick();
  assert.equal(panel.prompt.value, "draft B");
  assert.equal(panel.agentWorking.value, false);
  assert.doesNotMatch(panel.liveActivityLabel.value, /Compact/);
  assert.equal(panel.canSend.value, true);
  const b = panel.handleSend();
  await nextTick();
  assert.deepEqual(stub.sentPrompts().map(p => [p.sessionId, p.text]), [[4, "prompt A"], [1828, "draft B"]]);
  assert.equal(store.queuedCount("1828"), 0);
  first.reject(new Error("A refused"));
  await a;
  assert.equal(panel.errorText.value, null);
  assert.equal(panel.prompt.value, "");
  assert.equal(panel.canQueue.value, false, "an empty composer cannot queue");
  panel.prompt.value = "follow-up B";
  assert.equal(panel.canQueue.value, true);
  second.resolve();
  await b;
  assert.equal(panel.prompt.value, "follow-up B");
  props.workspace.id = 3;
  await store.selectSession({ id: 4, workspaceId: 3 });
  await nextTick();
  assert.equal(panel.prompt.value, "prompt A");
  assert.equal(panel.errorText.value, "A refused");
  assert.equal(panel.canSend.value, true);
});

test("concurrent first sends select only the workspace still on screen", async (t) => {
  store.clearSession();
  stub.resetSentPrompts();
  const first = Promise.withResolvers<unknown>();
  const second = Promise.withResolvers<unknown>();
  let starts = 0;
  stub.setStartSessionHandler(() => ++starts === 1 ? first.promise : second.promise);
  const { panel, props, data, unmount } = mountPanel(5);
  t.after(unmount);
  panel.prompt.value = "first A";
  const a = panel.handleSend();
  await panel.handleSend();
  assert.equal(starts, 1, "a double submit cannot create two sessions");
  props.workspace.id = 6;
  assert.equal(panel.prompt.value, "");
  panel.prompt.value = "first B";
  const b = panel.handleSend();
  first.resolve({ sessionId: "51", workspaceId: 5, status: "spawning" });
  await a;
  assert.equal(panel.prompt.value, "first B");
  assert.equal(panel.agentWorking.value, true);
  second.resolve({ sessionId: "61", workspaceId: 6, status: "spawning" });
  await b;
  assert.equal(panel.currentSession.value?.sessionId, "61");
  assert.equal(panel.prompt.value, "");
  assert.equal(data.size, 0);
  assert.deepEqual(store.queuedPrompts("51"), ["first A"]);
  assert.deepEqual(store.queuedPrompts("61"), ["first B"]);
});

test("a first-send rejection preserves the migrated draft, and retry clears it even offscreen", async (t) => {
  store.clearSession();
  stub.resetSentPrompts();
  stub.setStartSessionHandler(async () => ({ sessionId: "81", workspaceId: 8, status: "ready" }));
  stub.setSendPromptError("not accepted");
  const { panel, data, unmount } = mountPanel(8);
  t.after(unmount);
  panel.prompt.value = "first prompt";
  await panel.handleSend();
  assert.equal(panel.prompt.value, "first prompt");
  assert.equal(panel.errorText.value, "not accepted");
  assert.equal(data.has("nabla.draft.new.8"), false);
  const retry = Promise.withResolvers<void>();
  stub.setSendPromptHandler(() => retry.promise);
  const sending = panel.handleSend();
  stub.setLiveSessionIds(["81", "82"]);
  await store.selectSession({ id: 82, workspaceId: 8 });
  panel.prompt.value = "other draft";
  retry.resolve();
  await sending;
  assert.equal(panel.prompt.value, "other draft");
  await store.selectSession({ id: 81, workspaceId: 8 });
  assert.equal(panel.prompt.value, "");
  assert.equal(panel.errorText.value, null);
  assert.equal(data.get("nabla.draft.82"), "other draft");
});

test("a paste finishing in another chat stays in the source draft", async (t) => {
  stub.setLiveSessionIds(["71", "72"]);
  const source = { id: 71, workspaceId: 7 };
  await store.selectSession(source);
  const { panel, unmount } = mountPanel(7);
  t.after(unmount);
  const read = Promise.withResolvers<ArrayBuffer>();
  const paste = panel.handlePasteFiles([{
    name: "pasted.txt", size: 2, type: "text/plain",
    slice: () => ({ arrayBuffer: () => read.promise, text: async () => "ok" }),
  }]);
  await store.selectSession({ id: 72, workspaceId: 7 });
  assert.equal(panel.fileReading.value, 0);
  read.resolve(new ArrayBuffer(0));
  await paste;
  assert.equal(panel.files.value.length, 0);
  await store.selectSession(source);
  assert.equal(panel.files.value[0]?.name, "pasted.txt");
});

function flush(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

function pastedFile(name: string) {
  return {
    name,
    size: 2,
    type: "text/plain",
    slice: () => ({
      arrayBuffer: async () => new Uint8Array([104, 105]).buffer,
      text: async () => "hi",
    }),
  };
}

test("a direct submit clears text and attachments immediately during compaction and queues a follow-up", async (t) => {
  const id = "310";
  const workspaceId = 31;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([id]);
  stub.resetSentPrompts();
  const first = Promise.withResolvers<void>();
  stub.setSendPromptHandler(() => first.promise);
  await store.selectSession({ id: 310, workspaceId });
  const { panel, unmount } = mountPanel(workspaceId);
  t.after(unmount);

  await panel.handlePasteFiles([pastedFile("note.txt")]);
  assert.equal(panel.files.value.length, 1);
  panel.prompt.value = "first prompt";
  await nextTick();
  const sending = panel.handleSend();
  await nextTick();

  // The optimistic user turn is already in the conversation, so the composer
  // releases its text and attachment while Pi is still in preflight.
  assert.deepEqual(
    store.sessionBuffer(id)?.transcript.map((message) => message.role),
    ["user"],
  );
  assert.equal(panel.prompt.value, "");
  assert.equal(panel.files.value.length, 0);

  stub.emitAgentEvent(id, { type: "other", kind: "compaction_start" });
  assert.match(panel.liveActivityLabel.value, /Compact/);
  panel.prompt.value = "follow-up";
  await nextTick();
  assert.equal(panel.canQueue.value, true);
  await panel.handleSend();
  assert.deepEqual(store.queuedPrompts(id), ["follow-up"]);
  assert.equal(panel.prompt.value, "");
  assert.equal(stub.sentPrompts().length, 1, "the follow-up waits, it is not sent twice");

  stub.emitAgentEvent(id, { type: "other", kind: "compaction_end" });
  first.resolve();
  await sending;
  stub.emitAgentEvent(id, { type: "agent_start" });
  stub.emitAgentEvent(id, {
    type: "turn_end",
    message: { role: "assistant", stopReason: "stop" },
    toolResults: [],
    stopReason: "stop",
  });
  await flush();
  assert.deepEqual(
    stub.sentPrompts().map((call) => call.text.split("\n")[0]),
    ["first prompt", "follow-up"],
  );
  assert.deepEqual(
    store.sessionBuffer(id)?.transcript.filter((message) => message.role === "user").map((message) => message.text.split("\n")[0]),
    ["first prompt", "follow-up"],
  );
  assert.equal(store.queuedCount(id), 0);
});

test("a failed direct send keeps the newer draft intact and restores the failed draft only on request", async (t) => {
  const failedId = "320";
  const otherId = "321";
  const workspaceId = 32;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([failedId, otherId]);
  stub.resetSentPrompts();
  const failed = Promise.withResolvers<void>();
  stub.setSendPromptHandler(() => failed.promise);
  await store.selectSession({ id: 320, workspaceId });
  const { panel, unmount } = mountPanel(workspaceId);
  t.after(unmount);

  await panel.handlePasteFiles([pastedFile("first.txt")]);
  panel.prompt.value = "no perder";
  panel.handleToggleIntent("browser");
  await nextTick();
  const sending = panel.handleSend();
  await nextTick();
  assert.equal(panel.prompt.value, "");
  assert.equal(panel.files.value.length, 0);
  assert.deepEqual(panel.intents.value, []);

  // A newer draft in the same session is never merged with the failed one.
  panel.prompt.value = "borrador nuevo";
  await panel.handlePasteFiles([pastedFile("newer.txt")]);
  panel.handleToggleIntent("web-search");
  // Navigating away does not move the failure into the other chat.
  await store.selectSession({ id: 321, workspaceId });
  panel.prompt.value = "otra sesion";
  await nextTick();

  failed.reject(new Error("cancelled during preflight"));
  await sending;
  assert.equal(panel.prompt.value, "otra sesion");
  assert.equal(panel.errorText.value, null);
  assert.equal(panel.files.value.length, 0);

  await store.selectSession({ id: 320, workspaceId });
  await nextTick();
  assert.equal(panel.prompt.value, "borrador nuevo");
  assert.equal(panel.errorText.value, "cancelled during preflight");
  assert.deepEqual(panel.files.value.map((file) => file.name), ["newer.txt"]);
  assert.deepEqual(panel.intents.value, ["web-search"]);
  assert.equal(panel.hasFailedDraft.value, true);
  assert.equal(panel.canRestoreFailedDraft.value, false);

  // Restoring is explicit and refuses a non-empty composer.
  panel.restoreFailedDraft();
  assert.equal(panel.prompt.value, "borrador nuevo");
  assert.deepEqual(panel.files.value.map((file) => file.name), ["newer.txt"]);
  assert.deepEqual(panel.intents.value, ["web-search"]);
  assert.equal(panel.hasFailedDraft.value, true);

  // Clearing the newer draft keeps the snapshot available and restores one unit.
  panel.prompt.value = "";
  panel.handleRemoveFile(panel.files.value[0].id);
  panel.handleToggleIntent("web-search");
  await nextTick();
  assert.equal(panel.canRestoreFailedDraft.value, true);
  panel.restoreFailedDraft();
  await nextTick();
  assert.equal(panel.prompt.value, "no perder");
  assert.deepEqual(panel.files.value.map((file) => file.name), ["first.txt"]);
  assert.deepEqual(panel.intents.value, ["browser"]);
  assert.equal(panel.hasFailedDraft.value, false);
  assert.equal(panel.canRestoreFailedDraft.value, false);
  assert.equal(panel.errorText.value, "cancelled during preflight");
  assert.equal(stub.sentPrompts().length, 1, "restoring never resends");

  // A second restore cannot duplicate the restored draft.
  panel.restoreFailedDraft();
  assert.equal(panel.prompt.value, "no perder");
  assert.deepEqual(panel.files.value.map((file) => file.name), ["first.txt"]);
  assert.deepEqual(panel.intents.value, ["browser"]);
});

test("native ACP prompt suggestions stay per-session, drop late busy frames and clear on turn or exit", async () => {
  await store.ensureSessionEvents();
  // Idle sessions accept native suggestions independently (including background sessions).
  stub.emitAgentEvent("701", { type: "prompt_suggestion", suggestion: "Run cargo test" });
  stub.emitAgentEvent("702", { type: "prompt_suggestion", suggestion: "Open the diff" });
  assert.equal(store.sessionPromptSuggestion("701"), "Run cargo test");
  assert.equal(store.sessionPromptSuggestion("702"), "Open the diff");

  // Starting a turn clears the suggestion and drops a late frame arriving while busy.
  stub.emitAgentEvent("701", { type: "agent_start" });
  assert.equal(store.sessionPromptSuggestion("701"), null);
  stub.emitAgentEvent("701", { type: "prompt_suggestion", suggestion: "Stale from previous turn" });
  assert.equal(store.sessionPromptSuggestion("701"), null);
  assert.equal(store.sessionPromptSuggestion("702"), "Open the diff", "background session unaffected");

  // Ending the turn allows a fresh suggestion, and an empty frame withdraws it.
  stub.emitAgentEvent("701", { type: "agent_end", messages: [] });
  stub.emitAgentEvent("701", { type: "prompt_suggestion", suggestion: "Fresh follow-up" });
  assert.equal(store.sessionPromptSuggestion("701"), "Fresh follow-up");
  stub.emitAgentEvent("701", { type: "prompt_suggestion" });
  assert.equal(store.sessionPromptSuggestion("701"), null);

  // Process stop / crash / exit clears any held suggestion.
  stub.emitAgentEvent("702", { type: "process_status", status: "stopped" });
  assert.equal(store.sessionPromptSuggestion("702"), null);
  stub.emitAgentEvent("702", { type: "prompt_suggestion", suggestion: "Before exit" });
  assert.equal(store.sessionPromptSuggestion("702"), "Before exit");
  stub.emitAgentEvent("702", { type: "process_exit", code: 0, stderrTail: [] });
  assert.equal(store.sessionPromptSuggestion("702"), null);
});
