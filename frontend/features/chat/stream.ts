import type { ChatFrame } from "@/types/api";

/**
 * Reads one answer off its SSE stream and closes when it ends.
 *
 * `EventSource` reconnects on its own after a dropped connection. That is the
 * wrong reflex here: the answer keeps being written server-side, and a second
 * connection would be refused while it is. So any transport error closes the
 * stream and reports it as a final `error` frame — the finished answer can be
 * read back from the conversation later.
 *
 * Returns a function that stops listening.
 */
export function openReplyStream(url: string, onFrame: (frame: ChatFrame) => void): () => void {
  const source = new EventSource(url, { withCredentials: true });
  let finished = false;

  const finish = (frame: ChatFrame) => {
    if (finished) return;
    finished = true;
    source.close();
    onFrame(frame);
  };

  source.onmessage = (event: MessageEvent<string>) => {
    let frame: ChatFrame;
    try {
      frame = JSON.parse(event.data) as ChatFrame;
    } catch {
      return;
    }
    if (frame.type === "done" || frame.type === "error") finish(frame);
    else if (!finished) onFrame(frame);
  };

  source.onerror = () =>
    finish({
      type: "error",
      code: "connection",
      message: "Lost the connection while answering. Say \"history\" in a moment to read the finished answer.",
    });

  return () => {
    finished = true;
    source.close();
  };
}
