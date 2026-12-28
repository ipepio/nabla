import { type TranscriptImage } from "../transcript-images";
import type { CompactionStatus, RuntimeStatus, StopReason } from "../../contracts/agent-events";
import type { PromptImage, TranscriptRole, UiAnswer } from "../../contracts/types";

/** One tool call of a session, kept as the compact chip the panel renders. */
export interface ToolEntry {
  toolCallId: string;
  toolName: string;
  state: "running" | "done" | "error";
  /**
   * The human turn this call was made for: the id of the message the human sent
   * (`pushUserTurn`), never the id of an assistant message.
   *
   * This is the attribution the panel groups by (S1/S5 of
   * `chat-turn-groups.md`): one human turn can take a dozen steps, and all of
   * their work belongs to the same disclosure. A call that arrives before any
   * human turn is attributed to its own step, so a chip is never unattributed;
   * the panel then keeps it in the turn it was rendered under.
   */
  turnId: string;
  /**
   * The step the call ran in: the assistant message this call belongs to.
   *
   * Stamped at tool start from `ensureLiveMessageId`, which is the same id the
   * step flushes into, so a tool that started before any text still ends up
   * attributed to the message the step produces. The panel uses it to place the
   * chips next to their own step's reasoning, inside the turn's disclosure.
   */
  stepId: string;
  /**
   * `run_agent` only: the child this call delegated to (H4 of
   * `odd/tasks/subagent-helpers.md`). Absent for every other tool, and half-filled
   * while the call is still on its way — see `SubagentCall`. The helper card in the
   * turn reads it; nothing else does.
   */
  subagent?: SubagentCall;
  /** Concise command or parameter preview from `tool_execution_start` / `update`. */
  input?: string | null;
  /** Tail-capped stdout/stderr/text output streamed from `update` / `end`. */
  output?: string | null;
  /** Whether this tool represents a shell/command execution (`bash`, ACP `execute`, etc.). */
  isShell?: boolean;
}

/**
 * What one `run_agent` call delegated to, as the bridge reported it (H4 of
 * `odd/tasks/subagent-helpers.md`).
 *
 * The call is the only handle the chat has on a child before the child's index row
 * is loaded, so the two halves of the link are stamped where they arrive: `agent`
 * (and the optional run `name`) from the call's own arguments on
 * `tool_execution_start`, `sessionPath` (and the extension's own status word) from
 * the answer's `details` on `tool_execution_end`. A field the event did not carry
 * stays `null` — nothing here is inferred, so the card can say honestly when it
 * cannot point at a child yet.
 */
export interface SubagentCall {
  /** The agent definition the call ran, from its arguments. */
  agent: string | null;
  /** The run name the call asked for, from its arguments (`null` when unnamed). */
  name: string | null;
  /** The child's own pi JSONL file, from the result's details. */
  sessionPath: string | null;
  /** The status word the extension answered with (`running`, `done`, `failed`, …). */
  outcome: string | null;
}

/**
 * One completed entry of a session's transcript, as this UI renders it.
 *
 * It extends pi's own line (`TranscriptMessage`, read back from the JSONL file)
 * with UI-only state: `id` is this store's stable handle on the message and
 * `reasoning` is what pi streamed as `thinking_delta` for the same turn. Neither
 * crosses the contracts seam — the Rust DTOs stay exactly as pi wrote them.
 */
/** Per-response performance & token telemetry attached to an assistant message. */
export interface ResponseMetrics {
  durationMs?: number;
  ttftMs?: number;
  inputTokens?: number;
  outputTokens?: number;
  cacheReadTokens?: number;
  reasoningTokens?: number;
  totalTokens?: number;
  tokensPerSecond?: number;
  costUsd?: number;
}

export interface ChatMessage {
  /** Stable for as long as the store lives; keys the reasoning open/closed state. */
  id: string;
  role: TranscriptRole;
  text: string;
  at: string | null;
  /**
   * The images that travelled with this human turn, as the live send had them or
   * as pi's JSONL file read them back. UI-only state like `reasoning`: the
   * contracts seam keeps the payload in `TranscriptMessage.images`, while the
   * stored preview only marks the turn (`PreviewMessage.hasImages`), and the
   * bubble paints either the wire image or its compact, lossless binary copy.
   */
  images?: TranscriptImage[];
  /**
   * The human turn this entry answered: the id of the human message that opened
   * the exchange (S5 of `chat-turn-groups.md`).
   *
   * Present only on assistant messages this store stamped live. Entries read
   * back from pi's JSONL file and from the stored preview have none — nothing is
   * persisted for it — so the panel derives the groups of a recovered transcript
   * from message order (a `user` line opens a turn) and this field only confirms
   * the attribution of the live ones.
   */
  turnId?: string;
  /** The turn's reasoning, absent when pi streamed none. */
  reasoning?: string;
  /** Timing, token counts, throughput and cost for this assistant reply. */
  metrics?: ResponseMetrics;
  /**
   * Why this turn did not end on its own, when it did not (S3 of
   * `turn-continuity.md`): `aborted`, `length` or `error`, with pi's own
   * explanation when it sent one.
   *
   * It belongs to the turn, not to one of its steps or chips, so the panel can
   * say so beside the exchange and offer to continue it. UI-only state like
   * `reasoning`: nothing about it is persisted, and a transcript recovered from
   * pi's file or from the stored preview carries none.
   */
  interruption?: TurnInterruption;
  /**
   * Present when this entry is a question the agent asked and the human
   * answered (or cancelled), rather than a line of dialogue (S3 of
   * `agent-question-bridge.md`). The panel renders it as the settled card, so
   * the exchange stays in the conversation after the request is gone.
   */
  question?: SettledQuestion;
}

/**
 * Why one turn was cut short (S3 of `turn-continuity.md`), as pi reported it.
 *
 * Only the reasons that mean "this turn did not end on its own" are kept: a
 * normal `stop` or `toolUse`, pi's `pending` placeholder and its own `deferred`
 * queueing announce nothing, and neither does a word from a pi newer than this
 * build — an unknown reason is never guessed into an alarming notice.
 */
export interface TurnInterruption {
  /** pi's word: `aborted` | `length` | `error`. */
  stopReason: StopReason;
  /** What pi said went wrong, for an `error` stop; `null` when it said nothing. */
  errorMessage: string | null;
}

/**
 * One question of the agent's, moved out of "the agent is blocked" into history
 * (S3 of `agent-question-bridge.md`).
 *
 * It carries the request as pi sent it plus what the human did with it, which is
 * enough to render the card read-only: the request id belongs to a protocol
 * exchange that is already closed, so it is not kept.
 */
export interface SettledQuestion {
  /** pi's wire discriminator: `select` | `confirm` | `input` | ... */
  method: string;
  /** The question itself; `""` when pi sent none. */
  title: string;
  /** `select` only, oldest-first as pi sent them; `[]` for every other method. */
  options: string[];
  /** `confirm` only: what exactly was confirmed. */
  message: string | null;
  /** `input` only: the hint the empty field carried. */
  placeholder: string | null;
  /** What the human answered, or `null` when it was cancelled. */
  answer: UiAnswer | null;
}

/**
 * One prompt waiting in a session's queue (S3), with the handle of the pending
 * transcript entry it already owns. The id is minted once, at enqueue time, so
 * the entry that waits and the entry that is finally sent are the same message.
 */
export interface QueuedPrompt {
  /** Id of the transcript entry the human already sees, muted. */
  id: string;
  /** What pi will receive when the queue drains. */
  text: string;
  /**
   * S1-S2 of `odd/tasks/composer-image-input.md`: the images that travel with this
   * prompt, already pi's `ImageContent`. Held in memory while it waits; when it is
   * sent they also enter the turn and pi's JSONL, and the stored preview keeps only
   * a `hasImages` marker for the turn, exactly like an attachment sent directly.
   */
  images: PromptImage[];
  /**
   * S3 of `odd/tasks/composer-tools-pdf.md`: what the queue row and the turn's
   * transcript entry say — the typed text plus a label for the attachments that
   * travel with it. `null` means "derive it from the text and the images", which is
   * what every prompt without a PDF or a tool request keeps doing.
   *
   * The label never carries the PDF's extracted text: the queue keeps the prompt
   * that will be sent and a human-readable name for what came with it.
   */
  display: string | null;
  /**
   * The prompt was typed before its pi process existed (`spawning`), so it waits
   * for the process, not for a turn. It is the one entry a drain may send with
   * the queue preference off: waiting for a process that does not exist yet is
   * never optional, while waiting for a working agent is the preference's own
   * decision.
   */
  awaitingProcess: boolean;
}

/**
 * One question the session's agent is blocked on (S3 of
 * `agent-question-bridge.md`), as the chat renders it.
 *
 * Not a transcript message: it is a live request, not history. It lives in the
 * session's buffer so a question survives switching to another session and back
 * (it belongs to the session that asked it, S3), and it leaves the buffer only
 * when it is answered or when its process can no longer receive an answer.
 *
 * The wire shape comes from `AgentEvent::ExtensionUiRequest`, whose optional
 * fields are normalized here: a card always has a title, an option list and the
 * two method-specific fields, empty or absent rather than undefined.
 */
export interface PendingQuestion {
  /** Only the first-party ask_select tool opts into a write-in. */
  allowCustom?: boolean;
  /** pi's request id; the answer must echo it verbatim. */
  id: string;
  /** pi's wire discriminator: `select` | `confirm` | `input` | `editor`. */
  method: string;
  /** The question itself; `""` when pi sent none. */
  title: string;
  /** `select` only, oldest-first as pi sent them; `[]` for every other method. */
  options: string[];
  /** `confirm` only: what exactly is being confirmed. */
  message: string | null;
  /** `input` only: the hint shown inside the empty field. */
  placeholder: string | null;
}

/**
 * Everything one session has accumulated. One of these exists per session the
 * store has seen, whether or not it is on screen: that is what makes S4 work.
 */
export interface SessionBuffer {
  /** Completed turns, oldest first: seeded from pi's file, then appended live. */
  transcript: ChatMessage[];
  /** The assistant turn being streamed right now; flushed into `transcript`. */
  streamingText: string;
  /**
   * The reasoning pi is streaming for the turn in progress (`thinking_delta`).
   * It is folded into the message `flushStreaming` writes and then cleared: the
   * live field only ever holds the current turn, so a session switch shows a
   * completed turn's reasoning from the transcript and never from here.
   */
  streamingReasoning: string;
  /**
   * Id of the message being streamed. Minted on the turn's first delta and
   * reused by the message it flushes into, so the reasoning block a human opens
   * while it streams stays open once the turn lands in the transcript.
   */
  liveMessageId: string | null;
  /**
   * Id of the human message that opened the turn in progress — its `turnId`.
   *
   * Minted in `pushUserTurn`, so the human message id *is* the turn id: there is
   * no second id space to keep in sync. Every assistant message and every tool
   * chip pushed afterwards is attributed to it, which is what lets the panel
   * fold a whole 13-step turn into one disclosure (S1/S5 of
   * `chat-turn-groups.md`). It names the most recent human turn, so it keeps
   * pointing at it while the turn is being answered.
   */
  turnId: string | null;
  tools: ToolEntry[];
  status: RuntimeStatus | null;
  /** Runtime diagnosis (a crash's stderr tail) or the last command failure. */
  error: string | null;
  /**
   * Exit code of the last `process_exit`, so the status line can say
   * "pi is stopped (exit code N)" as it did before the buffers existed.
   */
  exitCode: number | null;
  /**
   * The agent is doing work for this session right now.
   *
   * This flag tracks the run itself. The drawer, composer and queue also
   * respect `compacting`, which can outlive a run.
   *
   * It goes up the moment a prompt is handed to pi — `sendUserTurn` and the
   * queue drain raise it *before* the bridge is asked — not on the first delta,
   * because pi working on an accepted prompt produces no event for a while
   * (model latency, a tool's own startup) and the panel used to read that silence
   * as "finished". Streaming and tool events raise it again for the rest of the
   * turn; `turn_end`, `agent_end`, `process_exit`, a stop or a crash lower it, and
   * so does a failed send, so a session is never left stuck working.
   */
  busy: boolean;
  /** Pi may compact before acknowledging a prompt or after a completed run. */
  compacting: boolean;
  compactionStatus?: CompactionStatus;
  /**
   * Owning workspace, remembered when the session is created, opened, seeded or
   * enqueued into. `send_prompt` takes the pair, so a queued prompt cannot be
   * sent without it; `null` for a session the store only learned about from an
   * event. While it is `null` the queue waits instead of being dropped.
   */
  workspaceId: number | null;
  /**
   * S3 of `chat-preferences-and-queue.md`: prompts the human sent while this
   * session's agent was working, oldest first. Per session, never global — a
   * queue belongs to the conversation it was typed into. One entry is shifted
   * and sent each time a turn ends, so it drains in order. A queue left over
   * after the toggle is turned off simply waits and drains on the next finished
   * turn once it is back on, and so does one whose session cannot be addressed
   * yet: an entry leaves this list only when it is really sent.
   *
   * Each entry already owns its transcript message (see `QueuedPrompt`): the
   * queue only says what is still waiting, it never holds the only copy of a
   * prompt the human typed.
   */
  queue: QueuedPrompt[];
  /**
   * S3: the questions this session's agent is blocked on, in arrival order.
   *
   * A stack, because pi allows any number of concurrent dialogs and each one
   * waits for its own answer: the first question asked is the first card. It is
   * cleared when the process stops or crashes — nobody can answer a dead
   * session — and an answered question is removed by id, never by position.
   */
  questions: PendingQuestion[];
  /**
   * S2 of `composer-inputs.md`: the thinking level pi CONFIRMED for this session
   * (`thinking_level_changed`), or `null` while it has announced nothing.
   *
   * It is the only truth the effort selector renders, because pi clamps a request
   * to what the model accepts: what the UI asked for is a wish, this is the level
   * the agent is really reasoning at. `null` means "pi has not said", which the
   * selector shows as the persisted default rather than inventing a value.
   */
  thinkingLevel: string | null;
  /**
   * Native follow-up prompt suggestion pushed by an ACP agent after the last
   * completed turn (`prompt_suggestion`), or `null` when none is held.
   */
  promptSuggestion: string | null;
}
