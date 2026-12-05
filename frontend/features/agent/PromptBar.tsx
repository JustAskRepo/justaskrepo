"use client";

import { useEffect, useRef, useState } from "react";
import { EMPTY_HISTORY, remember, step } from "@/features/agent/promptHistory";
import type { RepoSummary } from "@/types/api";

const MENTION = /@([\w.-]*)$/;

const PROMPT_ID = "prompt";

/** Puts the caret back in the prompt: after a confirmation, or a thread replaced under it. */
export function focusPrompt() {
  document.getElementById(PROMPT_ID)?.focus();
}

/**
 * The one input. Enter sends, Shift+Enter breaks the line, `@` picks a
 * repository to focus on, and `/` anywhere on the page jumps back here. Up and
 * Down walk through what was sent before, from the first and last line; Esc
 * clears the box.
 */
export default function PromptBar({
  repos,
  contextRepoId,
  onContextChange,
  onSubmit,
  draft = "",
}: {
  repos: RepoSummary[];
  contextRepoId: string | null;
  onContextChange: (repoId: string | null) => void;
  onSubmit: (prompt: string) => void;
  /** What the box starts with: a question a link carried in, left for the visitor to send. */
  draft?: string;
}) {
  const [value, setValue] = useState(draft);
  const [active, setActive] = useState(0);
  const [dismissed, setDismissed] = useState<string | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const history = useRef(EMPTY_HISTORY);

  const fragment = MENTION.exec(value)?.[1];
  const options =
    fragment === undefined || dismissed === value
      ? []
      : repos.filter((r) => r.full_name.toLowerCase().includes(fragment.toLowerCase())).slice(0, 6);
  const highlighted = Math.min(active, Math.max(options.length - 1, 0));
  const context = repos.find((r) => r.repository_id === contextRepoId);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement;
      if (e.key !== "/" || target.closest("input, textarea, [contenteditable]")) return;
      e.preventDefault();
      inputRef.current?.focus();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);

  function update(next: string) {
    setValue(next);
    setActive(0);
    const el = inputRef.current;
    if (el) {
      el.style.height = "auto";
      el.style.height = `${Math.min(el.scrollHeight, 200)}px`;
      el.style.overflowY = el.scrollHeight > 200 ? "auto" : "hidden";
    }
  }

  function choose(repo: RepoSummary) {
    onContextChange(repo.repository_id);
    update(value.replace(MENTION, ""));
    inputRef.current?.focus();
  }

  function send() {
    if (!value.trim()) return;
    history.current = remember(history.current, value);
    onSubmit(value);
    update("");
  }

  /** Up on the first line, Down on the last: elsewhere they move the caret. */
  function walk(e: React.KeyboardEvent<HTMLTextAreaElement>, direction: "older" | "newer") {
    const el = e.currentTarget;
    const caret = el.selectionStart;
    const onEdge = direction === "older" ? !value.slice(0, caret).includes("\n") : !value.slice(caret).includes("\n");
    if (!onEdge || el.selectionStart !== el.selectionEnd) return;
    const next = step(history.current, direction, value);
    if (!next) return;
    e.preventDefault();
    history.current = next.history;
    update(next.value);
  }

  function onKeyDown(e: React.KeyboardEvent<HTMLTextAreaElement>) {
    if (options.length > 0) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const step = e.key === "ArrowDown" ? 1 : -1;
        setActive((highlighted + step + options.length) % options.length);
        return;
      }
      if (e.key === "Enter" || e.key === "Tab") {
        e.preventDefault();
        choose(options[highlighted]);
        return;
      }
      if (e.key === "Escape") {
        setDismissed(value);
        return;
      }
    }
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      send();
      return;
    }
    if (e.key === "ArrowUp") walk(e, "older");
    else if (e.key === "ArrowDown") walk(e, "newer");
    else if (e.key === "Escape" && value) {
      history.current = { ...history.current, cursor: null, draft: "" };
      update("");
    }
  }

  return (
    <div className="relative">
      {options.length > 0 && (
        <ul
          id="repo-picker"
          role="listbox"
          aria-label="Repositories"
          className="panel-in absolute bottom-[calc(100%+0.5rem)] left-0 w-full max-w-sm overflow-hidden rounded-xl border border-white/10 bg-bg-soft py-1 shadow-2xl"
        >
          {options.map((repo, i) => (
            <li
              key={repo.repository_id}
              id={`repo-option-${i}`}
              role="option"
              aria-selected={i === highlighted}
              onMouseDown={(e) => {
                e.preventDefault();
                choose(repo);
              }}
              className={`cursor-pointer truncate px-3 py-2 text-sm ${i === highlighted ? "bg-white/8 text-ink" : "text-muted"}`}
            >
              {repo.full_name}
            </li>
          ))}
        </ul>
      )}

      <div className="glass flex flex-col gap-2 rounded-2xl px-3 py-2.5 focus-within:border-accent/40">
        {context && (
          <span className="inline-flex w-fit items-center gap-1 rounded-md bg-accent/15 py-0.5 pl-2 pr-1 text-xs text-ink">
            @{context.name}
            <button
              type="button"
              onClick={() => onContextChange(null)}
              aria-label={`Stop focusing on ${context.full_name}`}
              className="rounded px-1 text-muted hover:text-ink"
            >
              ×
            </button>
          </span>
        )}
        <textarea
          id={PROMPT_ID}
          ref={inputRef}
          rows={1}
          value={value}
          onChange={(e) => update(e.target.value)}
          onKeyDown={onKeyDown}
          autoFocus
          aria-label="Ask or tell JustAskRepo what to do"
          aria-controls={options.length > 0 ? "repo-picker" : undefined}
          aria-activedescendant={options.length > 0 ? `repo-option-${highlighted}` : undefined}
          aria-autocomplete="list"
          placeholder={context ? `Ask about ${context.name}…` : "Ask or index… (@ picks a repo)"}
          className="w-full resize-none overflow-y-hidden bg-transparent px-1 text-base text-ink outline-none placeholder:text-faint sm:text-[15px]"
        />
      </div>
    </div>
  );
}
