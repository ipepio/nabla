// Issue #9: sending while a session switch (or its first transcript read) is in
// flight must not lose the message visually or leave the session stuck as busy.
// The store sends to an explicit session, settles queued prompts into the
// transcript before the bridge round-trip, keeps a stale `agent_end` from closing
// the new turn, and still lets a legitimate final `agent_end` end it.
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
        return withJsonAttribute(nextResolve(candidate.href, context));
      }
    }
    return withJsonAttribute(nextResolve(specifier, context));
  },
});

const {
  enqueuePrompt,
  queuedCount,
  refreshLiveSessions,
  selectSession,
  sendUserTurn,
  sessionBuffer,
} = await import("../src/lib/session-store.ts");
const stub = await import("./support/commands-stub.ts");

function summary(id: number, workspaceId: number) {
  return {
    id,
    workspaceId,
    piSessionPath: `/tmp/${id}.jsonl`,
    title: null,
    model: null,
    startedAt: "2026-12-12T00:00:00Z",
    updatedAt: "2026-12-12T00:00:00Z",
    parentSessionId: null,
  };
}

function deferred<T>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function flush(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

function dto(id: number, workspaceId: number, status: string) {
  return {
    sessionId: String(id),
    workspaceId,
    piSessionPath: `/tmp/${id}.jsonl`,
    pid: 1,
    status,
  };
}

test("a remote turn reaches its workstation chat without changing local selection", async () => {
  const {executeJob} = await import('../src/lib/remote-host.ts');
  const {activeSessionId} = await import('../src/lib/session-store.ts');
  const target = {sessionId:99201,workspaceId:11};
  stub.setSessionPreview(null);stub.setSessionTranscript([]);
  stub.setLiveSessionIds(['99201','99202']);
  stub.setSendPromptHandler(async (ws,id,prompt)=>{
    assert.deepEqual([ws,id,prompt],[11,99201,'hello']);
  });
  await selectSession(summary(99202,11));
  const submit = (text:string) => executeJob({target,task:{kind:'send',text,images:[]}});
  assert.equal(await submit('hello'),true);
  assert.equal(activeSessionId.value,'99202');
  assert.equal(await submit('later'),true);
  const state = await executeJob({target,task:{kind:'state'}});
  assert.equal(state.queued[0].text,'later');
  assert.equal(await executeJob({target,task:{kind:'cancel',itemId:state.queued[0].id}}),true);
  assert.equal(queuedCount('99201'),0);
  stub.emitAgentEvent('99201',{type:'extension_ui_request',method:'confirm',title:'Continue?',id:'q'});
  const q=(await executeJob({target,task:{kind:'state'}})).questions[0];
  const task={kind:'answer',question:q,answer:{confirmed:true}};
  assert.equal(await executeJob({target,task}),true);
  assert.equal(await executeJob({target,task}),null);
  assert.equal(activeSessionId.value,'99202');
  const admin={id:'local-admin:abc',method:'local_admin',message:'fixed operation',options:[],title:'Review',placeholder:null};
  stub.emitAgentEvent('99201',{type:'extension_ui_request',...admin});
  assert.equal((await executeJob({target,task:{kind:'state'}})).questions.length,0);
  assert.equal(await executeJob({target,task:{...task,question:admin}}),null);
  assert.equal(sessionBuffer('99201')?.questions.length,1);
  stub.emitAgentEvent('99201',{type:'local_approval_expired',id:admin.id});
  stub.emitAgentEvent('99201',{type:'extension_ui_request',...admin});
  assert.equal(sessionBuffer('99201')?.questions.length,0,'delayed inbox replay cannot resurrect an expired ticket');
  stub.emitAgentEvent('99201',{type:'agent_end',messages:[]});
});

test("attaching to a queued task neither reopens Pi nor resends its initial prompt", async () => {
  const task = summary(970, 11);
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([]);
  stub.resetSentPrompts();
  let opens = 0;
  stub.setOpenSessionHandler(async () => { opens++; return dto(task.id, 11, "ready"); });
  try {
    await selectSession(task, { taskInstructions: "Draft the report" });
    await selectSession(task, { taskInstructions: "Draft the report" });
    assert.equal(opens, 0);
    assert.deepEqual(stub.sentPrompts(), []);
    assert.deepEqual(sessionBuffer(String(task.id))?.transcript.map(m => m.text), ["Draft the report"]);
  } finally {
    stub.setOpenSessionHandler(null);
  }
});

test("a drained queued prompt is visible before the bridge answers and survives switching away", async () => {
  const id = 901;
  const other = 902;
  const workspaceId = 11;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([String(id), String(other)]);
  stub.resetSentPrompts();
  stub.resetTranscriptReads();
  await selectSession(summary(id, workspaceId));

  let resolveSend: (() => void) | null = null;
  stub.setSendPromptHandler(
    () =>
      new Promise<void>((resolve) => {
        resolveSend = resolve;
      }),
  );

  enqueuePrompt(String(id), "second", workspaceId, [], null);
  assert.equal(queuedCount(String(id)), 1);

  // A terminal turn_end drains the queue. The queued prompt must enter the
  // visible conversation immediately, not stay invisible during the IPC await.
  stub.emitAgentEvent(String(id), {
    type: "turn_end",
    message: { role: "assistant", stopReason: "stop" },
    toolResults: [],
    stopReason: "stop",
  });
  const buffer = sessionBuffer(String(id));
  assert.equal(buffer?.queue.length, 0, "the queue entry really left the queue");
  assert.deepEqual(
    buffer?.transcript.map((message) => [message.role, message.text]),
    [["user", "second"]],
    "the drained prompt is visible while the send is still in flight",
  );
  assert.equal(buffer?.busy, true);

  // Switching to another session while the send resolves does not touch this
  // session's conversation.
  await selectSession(summary(other, workspaceId));
  assert.deepEqual(
    sessionBuffer(String(id))?.transcript.map((message) => message.text),
    ["second"],
  );

  assert.ok(resolveSend !== null);
  resolveSend!();
  await Promise.resolve();

  // The trailing agent_end of the turn that ended belongs to the previous run:
  // it must not clear the new work's busy flag or close its turn.
  stub.emitAgentEvent(String(id), { type: "agent_end", messages: [] });
  assert.equal(sessionBuffer(String(id))?.busy, true, "stale agent_end keeps busy");
  assert.deepEqual(
    sessionBuffer(String(id))?.transcript.map((message) => message.text),
    ["second"],
  );

  // The new run's own final events close it normally.
  stub.emitAgentEvent(String(id), { type: "agent_start" });
  stub.emitAgentEvent(String(id), {
    type: "turn_end",
    message: { role: "assistant", stopReason: "stop" },
    toolResults: [],
    stopReason: "stop",
  });
  stub.emitAgentEvent(String(id), { type: "agent_end", messages: [] });
  assert.equal(sessionBuffer(String(id))?.busy, false, "new run ends not stuck busy");

  const calls = stub.sentPrompts();
  assert.equal(calls.length, 1);
  assert.equal(calls[0]?.sessionId, id, "the queued prompt went to its own session");
  assert.equal(calls[0]?.text, "second");
});

test("compaction is session-local and its end is not a turn boundary during prompt preflight", async () => {
  const id = "912";
  stub.setLiveSessionIds([id, "913"]);
  stub.resetSentPrompts();
  stub.setSendPromptHandler(async () => {});
  await selectSession(summary(912, 21));
  await sendUserTurn(id, 21, "first");
  const buffer = sessionBuffer(id);
  const phase = (kind: string) => stub.emitAgentEvent(id, { type: "other", kind });
  phase("compaction_start");
  assert.equal(buffer?.compacting, true);
  const status = { phase: "complete", reason: "threshold", model: "p/m", fallback: true, durationMs: 200, chars: 100 };
  stub.emitAgentEvent(id, { type: "compaction_status", status });
  assert.deepEqual(buffer?.compactionStatus, status);
  await selectSession(summary(913, 22));
  assert.equal(sessionBuffer("913")?.compactionStatus, undefined);
  assert.equal(sessionBuffer("913")?.compacting, false);
  enqueuePrompt(id, "next", 21);
  phase("compaction_end");
  assert.equal(buffer?.compacting, false);
  assert.equal(buffer?.busy, true);
  assert.equal(queuedCount(id), 1);
  stub.emitAgentEvent(id, { type: "agent_start" });
  stub.emitAgentEvent(id, { type: "agent_end", messages: [] });
  assert.equal(queuedCount(id), 0);
  phase("auto_compaction_start");
  assert.equal(buffer?.compacting, true);
  stub.emitAgentEvent(id, { type: "process_exit", code: 1 });
  assert.equal(buffer?.compacting, false);
  assert.equal(buffer?.busy, false);
});

test("a legitimate final agent_end is not ignored after a direct send", async () => {
  const id = 903;
  const workspaceId = 12;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([String(id)]);
  stub.resetSentPrompts();
  stub.setSendPromptHandler(async () => {});
  await selectSession(summary(id, workspaceId));

  await sendUserTurn(String(id), workspaceId, "quick");
  const buffer = sessionBuffer(String(id));
  assert.equal(buffer?.busy, true);
  assert.deepEqual(
    buffer?.transcript.map((message) => [message.role, message.text]),
    [["user", "quick"]],
  );

  // No terminal turn_end was pending from an older run: this agent_end is the
  // real end of the prompt just sent and must clear busy.
  stub.emitAgentEvent(String(id), { type: "agent_end", messages: [] });
  assert.equal(sessionBuffer(String(id))?.busy, false);
});

test("a send during the first transcript read reconciles without duplicates or re-reads", async () => {
  const id = 904;
  const workspaceId = 13;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([
    { role: "user", text: "hello", at: "2026-12-12T10:00:00Z" },
    { role: "assistant", text: "hi", at: "2026-12-12T10:00:01Z" },
  ]);
  stub.setLiveSessionIds([String(id)]);
  stub.resetSentPrompts();
  stub.resetTranscriptReads();
  stub.setSendPromptHandler(async () => {});
  await refreshLiveSessions();

  const selecting = selectSession(summary(id, workspaceId));
  const sending = sendUserTurn(String(id), workspaceId, "hello");
  const optimisticId = sessionBuffer(String(id))?.transcript[0]?.id;
  await sending;
  await selecting;

  const buffer = sessionBuffer(String(id));
  assert.equal(stub.transcriptReadCount(), 1);
  assert.deepEqual(
    buffer?.transcript.map((message) => [message.role, message.text]),
    [
      ["user", "hello"],
      ["assistant", "hi"],
      ["user", "hello"],
    ],
    "the historical hello and reply stay before the distinct new live hello",
  );
  assert.equal(
    buffer?.transcript[2]?.id,
    optimisticId,
    "the live message object survives",
  );
  assert.equal(buffer?.busy, true);

  // Returning to an already-read session must not trigger a full file re-read.
  await selectSession(summary(id, workspaceId));
  assert.equal(stub.transcriptReadCount(), 1);
  assert.equal(sessionBuffer(String(id))?.transcript.length, 3);
});

test("a confirmed boundary overlap is deduplicated without losing live identity", async () => {
  const id = 905;
  const workspaceId = 14;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([
    { role: "user", text: "old question", at: "2026-12-12T10:00:00Z" },
    { role: "assistant", text: "old answer", at: "2026-12-12T10:00:01Z" },
    { role: "user", text: "again", at: "2026-12-12T10:00:02Z" },
  ]);
  stub.setLiveSessionIds([String(id)]);
  stub.resetSentPrompts();
  stub.resetTranscriptReads();
  stub.setSendPromptHandler(async () => {});
  await refreshLiveSessions();

  const selecting = selectSession(summary(id, workspaceId));
  const sending = sendUserTurn(String(id), workspaceId, "again");
  const optimisticId = sessionBuffer(String(id))?.transcript[0]?.id;
  await sending;
  await selecting;

  const buffer = sessionBuffer(String(id));
  assert.equal(stub.transcriptReadCount(), 1);
  assert.deepEqual(
    buffer?.transcript.map((message) => [message.role, message.text]),
    [
      ["user", "old question"],
      ["assistant", "old answer"],
      ["user", "again"],
    ],
    "only the persisted suffix that equals the live head is treated as duplicate",
  );
  assert.equal(
    buffer?.transcript[2]?.id,
    optimisticId,
    "the optimistic message object is the overlapping one",
  );
});

test("a late openSession ready cannot revive a stopped session", async () => {
  const id = 906;
  const workspaceId = 15;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([]);
  stub.resetSentPrompts();
  stub.resetTranscriptReads();
  const openStarted = deferred<void>();
  const openResult = deferred<unknown>();
  stub.setOpenSessionHandler(() => {
    openStarted.resolve();
    return openResult.promise;
  });

  const selecting = selectSession(summary(id, workspaceId));
  await openStarted.promise;
  stub.emitAgentEvent(String(id), { type: "process_status", status: "stopped" });
  openResult.resolve(dto(id, workspaceId, "ready"));
  await selecting;
  stub.setOpenSessionHandler(null);

  const buffer = sessionBuffer(String(id));
  assert.equal(buffer?.status, "stopped", "the newer stop event wins");
  assert.equal(buffer?.error, null);
  assert.equal(buffer?.status === "ready", false);
});

test("a late openSession ready cannot wipe a newer crash error", async () => {
  const id = 907;
  const workspaceId = 16;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([]);
  stub.resetSentPrompts();
  stub.resetTranscriptReads();
  const openStarted = deferred<void>();
  const openResult = deferred<unknown>();
  stub.setOpenSessionHandler(() => {
    openStarted.resolve();
    return openResult.promise;
  });

  const selecting = selectSession(summary(id, workspaceId));
  await openStarted.promise;
  stub.emitAgentEvent(String(id), {
    type: "process_status",
    status: "crashed",
    error: "stderr tail",
  });
  openResult.resolve(dto(id, workspaceId, "ready"));
  await selecting;
  stub.setOpenSessionHandler(null);

  const buffer = sessionBuffer(String(id));
  assert.equal(buffer?.status, "crashed");
  assert.equal(buffer?.error, "stderr tail");
});

test("ready/running status churn does not drain the queue; idle not-live to live does", async () => {
  const id = 908;
  const workspaceId = 17;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([String(id)]);
  stub.resetSentPrompts();
  stub.resetTranscriptReads();
  stub.setSendPromptHandler(async () => {});
  await selectSession(summary(id, workspaceId));

  stub.emitAgentEvent(String(id), { type: "process_status", status: "ready" });
  enqueuePrompt(String(id), "queued", workspaceId, [], null);
  stub.emitAgentEvent(String(id), { type: "process_status", status: "running" });
  stub.emitAgentEvent(String(id), { type: "process_status", status: "ready" });
  assert.equal(queuedCount(String(id)), 1, "live-to-live churn keeps the queue");
  assert.equal(stub.sentPrompts().length, 0);

  stub.emitAgentEvent(String(id), { type: "process_status", status: "stopped" });
  stub.emitAgentEvent(String(id), { type: "process_status", status: "ready" });
  assert.equal(queuedCount(String(id)), 0);
  assert.deepEqual(
    stub.sentPrompts().map((call) => call.text),
    ["queued"],
  );
});

test("a not-live to live transition while busy waits for the turn to end", async () => {
  const id = 909;
  const workspaceId = 18;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([String(id)]);
  stub.resetSentPrompts();
  stub.resetTranscriptReads();
  stub.setSendPromptHandler(async () => {});
  await selectSession(summary(id, workspaceId));

  await sendUserTurn(String(id), workspaceId, "direct");
  stub.emitAgentEvent(String(id), { type: "process_status", status: "spawning" });
  enqueuePrompt(String(id), "queued", workspaceId, [], null);
  stub.emitAgentEvent(String(id), { type: "process_status", status: "ready" });
  assert.equal(queuedCount(String(id)), 1, "busy session does not drain on ready");
  assert.deepEqual(
    stub.sentPrompts().map((call) => call.text),
    ["direct"],
  );

  stub.emitAgentEvent(String(id), {
    type: "turn_end",
    message: { role: "assistant", stopReason: "stop" },
    toolResults: [],
    stopReason: "stop",
  });
  assert.equal(queuedCount(String(id)), 0);
  assert.deepEqual(
    stub.sentPrompts().map((call) => call.text),
    ["direct", "queued"],
  );
});

test("a terminal during a pending queue send drains the next prompt after unlock", async () => {
  const id = 910;
  const workspaceId = 19;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([String(id)]);
  stub.resetSentPrompts();
  stub.resetTranscriptReads();
  const firstSend = deferred<void>();
  stub.setSendPromptHandler((_workspaceId, _sessionId, text) =>
    text === "first" ? firstSend.promise : Promise.resolve(),
  );
  await selectSession(summary(id, workspaceId));

  enqueuePrompt(String(id), "first", workspaceId, [], null);
  enqueuePrompt(String(id), "second", workspaceId, [], null);
  stub.emitAgentEvent(String(id), {
    type: "turn_end",
    message: { role: "assistant", stopReason: "stop" },
    toolResults: [],
    stopReason: "stop",
  });
  assert.deepEqual(
    stub.sentPrompts().map((call) => call.text),
    ["first"],
  );
  assert.equal(queuedCount(String(id)), 1);

  stub.emitAgentEvent(String(id), { type: "agent_start" });
  stub.emitAgentEvent(String(id), {
    type: "turn_end",
    message: { role: "assistant", stopReason: "stop" },
    toolResults: [],
    stopReason: "stop",
  });
  assert.equal(queuedCount(String(id)), 1, "drain waits while the send IPC is pending");
  assert.equal(stub.sentPrompts().length, 1);

  firstSend.resolve();
  await flush();
  assert.deepEqual(
    stub.sentPrompts().map((call) => call.text),
    ["first", "second"],
    "the terminal observed during the pending send replays after unlock",
  );
  assert.equal(queuedCount(String(id)), 0);
});

test("a replayed queue ID is ignored even on a copy, but equal text with a new ID is valid", async () => {
  const id = "948";
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([id]);
  stub.resetSentPrompts();
  stub.setSendPromptHandler(async () => {});
  await selectSession(summary(Number(id), 11));
  enqueuePrompt(id, "repeat", 11);
  const buffer = sessionBuffer(id)!;
  const replay = { ...buffer.queue[0] };
  enqueuePrompt(id, "repeat", 11);
  buffer.queue.push(replay);
  for (let turn = 0; turn < 3; turn++) {
    stub.emitAgentEvent(id, { type: "agent_start" });
    stub.emitAgentEvent(id, { type: "agent_end", messages: [] });
    await flush();
  }
  assert.equal(queuedCount(id), 0);
  assert.deepEqual(stub.sentPrompts().map((entry) => entry.text), ["repeat", "repeat"]);
});

test("a failed queue send does not recheck the queue", async () => {
  const id = 911;
  const workspaceId = 20;
  stub.setSessionPreview(null);
  stub.setSessionTranscript([]);
  stub.setLiveSessionIds([String(id)]);
  stub.resetSentPrompts();
  stub.resetTranscriptReads();
  const firstSend = deferred<void>();
  stub.setSendPromptHandler((_workspaceId, _sessionId, text) =>
    text === "first" ? firstSend.promise : Promise.resolve(),
  );
  await selectSession(summary(id, workspaceId));

  enqueuePrompt(String(id), "first", workspaceId, [], null);
  enqueuePrompt(String(id), "second", workspaceId, [], null);
  stub.emitAgentEvent(String(id), {
    type: "turn_end",
    message: { role: "assistant", stopReason: "stop" },
    toolResults: [],
    stopReason: "stop",
  });
  stub.emitAgentEvent(String(id), { type: "agent_start" });
  stub.emitAgentEvent(String(id), {
    type: "turn_end",
    message: { role: "assistant", stopReason: "stop" },
    toolResults: [],
    stopReason: "stop",
  });

  firstSend.reject(new Error("boom"));
  await flush();
  const buffer = sessionBuffer(String(id));
  assert.deepEqual(
    stub.sentPrompts().map((call) => call.text),
    ["first"],
    "failure does not immediately retry or send the next prompt",
  );
  assert.deepEqual(
    buffer?.queue.map((entry) => entry.text),
    ["first", "second"],
  );
  assert.equal(buffer?.error, "boom");
  assert.equal(buffer?.busy, false);

  // A later boundary may retry the exact same entry, without double echoing it.
  const retryId = buffer?.queue[0]?.id;
  stub.setSendPromptHandler(async () => {});
  stub.emitAgentEvent(String(id), { type: "agent_end", messages: [] });
  await flush();
  assert.deepEqual(stub.sentPrompts().map((call) => call.text), ["first", "first"]);
  assert.equal(buffer?.transcript.filter((row) => row.id === retryId).length, 1);
  assert.deepEqual(buffer?.queue.map((entry) => entry.text), ["second"]);
});
