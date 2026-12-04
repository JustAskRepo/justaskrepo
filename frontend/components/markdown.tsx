import { Fragment, type ReactNode } from "react";

/**
 * The Markdown answers are written in: fenced code, headings, lists, quotes,
 * rules, and inline code, bold, italics, links and `[n]` citations.
 *
 * Deliberately small and built from React elements, never from HTML strings,
 * so model output cannot inject markup. Links are kept only when they are
 * http(s). Incomplete input — an answer still streaming, a fence not yet
 * closed — renders as far as it goes.
 */

type Node =
  | { kind: "code"; lang: string; code: string }
  | { kind: "heading"; level: number; text: string }
  | { kind: "list"; ordered: boolean; items: { depth: number; text: string }[] }
  | { kind: "quote"; text: string }
  | { kind: "rule" }
  | { kind: "paragraph"; text: string };

const FENCE = /^\s*(```|~~~)\s*([\w+#.-]*)/;
const HEADING = /^(#{1,6})\s+(.*)$/;
const BULLET = /^(\s*)[-*+]\s+(.*)$/;
const NUMBERED = /^(\s*)\d+[.)]\s+(.*)$/;
const RULE = /^\s*([-*_])(\s*\1){2,}\s*$/;

/** Code quoted from inside a function keeps its indent; strip what every line shares. */
function dedent(lines: string[]): string {
  const indents = lines.filter((l) => l.trim() !== "").map((l) => /^[ \t]*/.exec(l)?.[0].length ?? 0);
  const common = indents.length > 0 ? Math.min(...indents) : 0;
  return lines.map((l) => l.slice(Math.min(common, l.length))).join("\n");
}

function parse(source: string): Node[] {
  const lines = source.replace(/\r\n?/g, "\n").split("\n");
  const nodes: Node[] = [];
  let paragraph: string[] = [];

  const flush = () => {
    if (paragraph.length > 0) nodes.push({ kind: "paragraph", text: paragraph.join("\n") });
    paragraph = [];
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const fence = FENCE.exec(line);
    if (fence) {
      flush();
      const code: string[] = [];
      while (++i < lines.length && !lines[i].trim().startsWith(fence[1])) code.push(lines[i]);
      nodes.push({ kind: "code", lang: fence[2], code: dedent(code) });
      continue;
    }
    if (line.trim() === "") {
      flush();
      continue;
    }
    if (RULE.test(line)) {
      flush();
      nodes.push({ kind: "rule" });
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      flush();
      nodes.push({ kind: "heading", level: heading[1].length, text: heading[2] });
      continue;
    }
    const item = BULLET.exec(line) ?? NUMBERED.exec(line);
    if (item) {
      flush();
      const ordered = !BULLET.test(line);
      const last = nodes.at(-1);
      const entry = { depth: Math.min(Math.floor(item[1].length / 2), 3), text: item[2] };
      if (last?.kind === "list" && last.ordered === ordered) last.items.push(entry);
      else nodes.push({ kind: "list", ordered, items: [entry] });
      continue;
    }
    if (line.startsWith(">")) {
      flush();
      const last = nodes.at(-1);
      const text = line.replace(/^>\s?/, "");
      if (last?.kind === "quote") last.text += `\n${text}`;
      else nodes.push({ kind: "quote", text });
      continue;
    }
    const last = nodes.at(-1);
    if (paragraph.length === 0 && last?.kind === "list" && /^\s{2,}/.test(line)) {
      last.items[last.items.length - 1].text += ` ${line.trim()}`;
      continue;
    }
    paragraph.push(line);
  }
  flush();
  return nodes;
}

const INLINE =
  /`([^`]+)`|\*\*(.+?)\*\*|\[(\d{1,3}(?:\s*,\s*\d{1,3})*)\]|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)|(?<![\w*])\*(?!\s)(.+?)(?<!\s)\*(?![\w*])/g;

function inline(text: string, cite: (n: number) => ReactNode, key = ""): ReactNode[] {
  const out: ReactNode[] = [];
  let at = 0;
  for (const m of text.matchAll(INLINE)) {
    const start = m.index ?? 0;
    if (start > at) out.push(text.slice(at, start));
    const k = `${key}${start}`;
    if (m[1] !== undefined) {
      out.push(
        <code key={k} className="rounded bg-white/[0.07] px-1 py-0.5 font-mono text-[0.85em] text-ink">
          {m[1]}
        </code>,
      );
    } else if (m[2] !== undefined) {
      out.push(<strong key={k} className="font-semibold text-ink">{inline(m[2], cite, `${k}b`)}</strong>);
    } else if (m[3] !== undefined) {
      for (const n of m[3].split(",")) out.push(<Fragment key={`${k}-${n.trim()}`}>{cite(Number(n))}</Fragment>);
    } else if (m[4] !== undefined) {
      out.push(
        <a key={k} href={m[5]} target="_blank" rel="noopener noreferrer" className="text-accent-2 underline-offset-2 hover:underline">
          {m[4]}
        </a>,
      );
    } else if (m[6] !== undefined) {
      out.push(<em key={k}>{inline(m[6], cite, `${k}i`)}</em>);
    }
    at = start + m[0].length;
  }
  if (at < text.length) out.push(text.slice(at));
  return out;
}

const HEADING_CLASS = ["text-lg", "text-base", "text-[15px]", "text-sm", "text-sm", "text-sm"];
const INDENT = ["", "ml-5", "ml-10", "ml-14"];

export default function Markdown({
  text,
  cite = (n) => `[${n}]`,
}: {
  text: string;
  cite?: (n: number) => ReactNode;
}) {
  return (
    <div className="flex flex-col gap-3 text-[15px] leading-relaxed text-ink/90">
      {parse(text).map((node, i) => {
        switch (node.kind) {
          case "code":
            return (
              <div key={i} className="overflow-hidden rounded-xl border border-line bg-black/30">
                {node.lang && (
                  <div className="border-b border-line px-3 py-1.5 font-mono text-[11px] text-faint">{node.lang}</div>
                )}
                <pre className="overflow-x-auto px-3 py-2.5 font-mono text-[13px] leading-relaxed text-ink">
                  <code>{node.code}</code>
                </pre>
              </div>
            );
          case "heading":
            return (
              <p key={i} role="heading" aria-level={node.level + 2} className={`${HEADING_CLASS[node.level - 1]} mt-1 font-semibold text-ink`}>
                {inline(node.text, cite)}
              </p>
            );
          case "list": {
            const List = node.ordered ? "ol" : "ul";
            return (
              <List key={i} className={`flex flex-col gap-1 pl-5 ${node.ordered ? "list-decimal" : "list-disc"} marker:text-faint`}>
                {node.items.map((item, j) => (
                  <li key={j} className={INDENT[item.depth]}>
                    {inline(item.text, cite, `${j}-`)}
                  </li>
                ))}
              </List>
            );
          }
          case "quote":
            return (
              <blockquote key={i} className="whitespace-pre-wrap border-l-2 border-line pl-3 text-muted">
                {inline(node.text, cite)}
              </blockquote>
            );
          case "rule":
            return <hr key={i} className="border-line" />;
          case "paragraph":
            return (
              <p key={i} className="whitespace-pre-wrap text-pretty">
                {inline(node.text, cite)}
              </p>
            );
        }
      })}
    </div>
  );
}
