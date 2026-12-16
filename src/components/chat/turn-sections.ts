// A tool-using assistant message can also address the human. Only internal
// work is collapsible. Keep consecutive work together until the next update.
import type { ChatMessage, ToolEntry } from "@/lib/session-store";
import type { TurnStep } from "./turn-groups";

interface Section {
  id: string;
  message: ChatMessage | null;
  steps: TurnStep[];
  tools: ToolEntry[];
}

export function turnSections(steps: TurnStep[], answer: ChatMessage | null, showReasoning: boolean) {
  const sections: Section[] = [];
  function say(message: ChatMessage) {
    sections.push({ id: `text:${message.id}`, message, steps: [], tools: [] });
  }
  for (const step of steps) {
    const message = step.message;
    const work = step.tools.length > 0 || step.notes.length > 0;
    // The final answer follows its reasoning. If interrupted after a progress
    // message, leave the update before the tools it introduced instead.
    const final = message && message.id === answer?.id && !work;
    if (message?.text && !final) say(message);
    if (work || (showReasoning && message?.reasoning)) {
      let section = sections.at(-1);
      if (!section || section.message) {
        section = { id: `work:${step.id}`, message: null, steps: [], tools: [] };
        sections.push(section);
      }
      section.steps.push(step);
      section.tools.push(...step.tools);
    }
    if (final) say(message);
  }
  return sections;
}
