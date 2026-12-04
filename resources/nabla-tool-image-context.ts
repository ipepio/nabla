import type { ContextEvent, ExtensionAPI } from "@earendil-works/pi-coding-agent";

type Messages = ContextEvent["messages"];

// Base64 characters are one byte each on the JSON wire. Leave headroom for
// prompts, text history, and user attachments; this is not a request-size limit.
export const TOOL_IMAGE_BUDGET = 8 * 1024 * 1024;

/** Project only model context. Keep the unmodified Pi history and user images. */
export function limitToolImages(messages: Messages, budget = TOOL_IMAGE_BUDGET): Messages | undefined {
  let remaining = budget;
  let filtered: Messages | undefined;
  for (let i = messages.length - 1; i >= 0; i--) {
    const message = messages[i];
    if (message.role !== "toolResult") continue;

    let content: typeof message.content | undefined;
    for (let j = message.content.length - 1; j >= 0; j--) {
      const block = message.content[j];
      if (block.type !== "image") continue;
      if (block.data.length <= remaining) {
        remaining -= block.data.length;
      } else {
        content ??= message.content.slice();
        content[j] = {
          type: "text",
          text: "[Tool image omitted from model context: image size budget exceeded.]",
        };
      }
    }
    if (content !== undefined) {
      filtered ??= messages.slice();
      filtered[i] = { ...message, content };
    }
  }
  return filtered;
}

export default function toolImageContext(pi: ExtensionAPI): void {
  pi.on("context", (event) => {
    const messages = limitToolImages(event.messages);
    if (messages !== undefined) return { messages };
  });
}
