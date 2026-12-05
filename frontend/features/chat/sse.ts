/**
 * Parses a server-sent event stream read with `fetch`, by the rules
 * `EventSource` applies: lines end in CRLF, LF or CR; `data:` lines collect
 * until a blank line dispatches them; a line starting with `:` is a comment
 * (the server's keep-alive). Only unnamed events are delivered, which is what
 * `onmessage` would see.
 *
 * Returns the function to feed decoded text into, in chunks of any size.
 */
export function createSseParser(onMessage: (data: string) => void): (chunk: string) => void {
  let buffer = "";
  let data: string[] = [];
  let event = "";

  const takeLine = (line: string) => {
    if (line === "") {
      if (data.length > 0 && (event === "" || event === "message")) onMessage(data.join("\n"));
      data = [];
      event = "";
      return;
    }
    if (line.startsWith(":")) return;
    const colon = line.indexOf(":");
    const field = colon === -1 ? line : line.slice(0, colon);
    const value = colon === -1 ? "" : line.slice(colon + 1).replace(/^ /, "");
    if (field === "data") data.push(value);
    else if (field === "event") event = value;
  };

  // A CR ends its line at once; an LF straight after it, even in the next
  // chunk, is the rest of a CRLF and is skipped.
  let afterCR = false;
  return (chunk) => {
    buffer += chunk;
    let start = 0;
    for (let i = 0; i < buffer.length; i += 1) {
      const c = buffer[i];
      if (c === "\n" && afterCR && i === start) {
        afterCR = false;
        start = i + 1;
        continue;
      }
      afterCR = false;
      if (c !== "\n" && c !== "\r") continue;
      takeLine(buffer.slice(start, i));
      afterCR = c === "\r";
      start = i + 1;
    }
    buffer = buffer.slice(start);
  };
}
