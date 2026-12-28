// Presentation only. Host tickets and Pi's standalone sudo gate both use this
// card. The OS always owns authentication; the card never collects secrets.
import type { PendingQuestion } from "@/lib/session-store";

type Question = Pick<PendingQuestion, "method" | "title" | "message" | "options">;

export function adminCommand(question: Question): string | null {
  const command = question.message;
  if (question.method === 'local_admin' && !question.options.length && command) return command;
  if (question.method !== "confirm" || question.options.length ||
      question.title !== "Nabla — Administrator authorization" || !command) return null;
  return /^[ \t]*(?:\/usr\/bin\/|\/bin\/)?sudo[ \t]+[\x20-\x7e\t]+$/.test(command) ? command : null;
}
