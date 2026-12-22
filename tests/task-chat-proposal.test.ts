import { test } from "node:test";
import assert from "node:assert/strict";
import { chatProposal } from "../src/components/tasks/chat-proposal.ts";

const offer = data => `Review this schedule.\n\n\`\`\`nabla-task\n${JSON.stringify(data)}\n\`\`\``;
const weekly = { kind: "weekly", start: "2027-01-04T09:00", zone: "Europe/Madrid" };
const create = { name: "Weekly report", instructions: "Prepare the weekly report.", mode: "autonomous", schedule: weekly };

test("a model-proposed task is an editable draft, never an authorization", () => {
  const card = chatProposal(offer(create));
  assert.equal(card?.action, "create");
  assert.equal(card?.draft?.schedule?.kind, "weekly");
  assert.equal(card?.draft?.schedule?.zone, "Europe/Madrid");
  assert.equal(card?.draft?.automatic, false);
  assert.equal(card?.draft?.access, null);
  assert.equal(card?.draft?.provider, "");
  assert.equal(card?.draft?.automation, null);
  assert.equal(card?.body, "Review this schedule.");
  assert.equal(chatProposal(offer({ ...create, automatic: true, access: { mode: "yolo" } })), null);
  assert.equal(chatProposal(offer({ ...create, workspaceId: 7 })), null);
});

test("ambiguous, malformed, oversized, ordinary or unfinished output stays plain chat", () => {
  for (const raw of [offer({ ...create, schedule: { ...weekly, zone: "bad/Zone" } }),
    offer({ ...create, schedule: { ...weekly, start: "2027-02-31T12:00" } }),
    offer(create).slice(0, -1), offer(create) + "\n" + offer(create),
    offer({ ...create, instructions: "x".repeat(40000) }), offer({ ...create, name: "" }),
    "```json\n{}\n```", "```nabla-task\n{\n```", offer({ ...create, schedule: null }) + "more"]) {
    assert.equal(chatProposal(raw), null);
  }
});

test("management proposals target a named task, not a path or a supplied revision", () => {
  for (const action of ["edit", "pause", "resume", "delete"]) {
    const card = chatProposal(offer({ action, name: "Report" }));
    assert.equal(card?.action, action);
    assert.equal(card?.draft, null);
    assert.equal(chatProposal(offer({action, name: "Report", revision: 1})), null);
  }
  assert.equal(chatProposal(offer({ action: "run", name: "Report" })), null);
});
