// Presentation only. The Pi hook owns consent and OS authentication. An agent
// title alone must never replace another question or hide part of its message.
import type { PendingQuestion } from "@/lib/session-store";

type Question = Pick<PendingQuestion, "method" | "title" | "message" | "options">;

export function adminCommand(question: Question): string | null {
  const command = question.message;
  if (question.method !== "confirm" || question.options.length ||
      question.title !== "Nabla — Administrator authorization" || !command) return null;
  return /^[ \t]*(?:\/usr\/bin\/|\/bin\/)?sudo[ \t]+[\x20-\x7e\t]+$/.test(command) ? command : null;
}
