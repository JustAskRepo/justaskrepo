"use client";

import { Suspense, useEffect } from "react";
import { useSearchParams } from "next/navigation";
import AmbientBackground from "@/components/ambient-background";
import AppNav from "@/components/app-nav";
import PromptBar from "@/features/agent/PromptBar";
import Thread from "@/features/agent/Thread";
import Welcome from "@/features/agent/Welcome";
import WorkspaceStatus from "@/features/agent/WorkspaceStatus";
import { useAgent } from "@/features/agent/useAgent";
import { useRepos } from "@/features/repos/useRepos";
import AccountOrb from "@/features/session/AccountOrb";
import { CONVERSATION_PARAM, QUESTION_PARAM, withoutQuestion } from "@/features/agent/url";

/**
 * The app is one conversation. Everything the old dashboard did by clicking —
 * listing, filtering, indexing, installing — is asked for in the prompt bar and
 * answered inline. The route stays `/dashboard` because Axum's post-login
 * redirect lands here.
 */
export default function DashboardPage() {
  // `useSearchParams` in a static export needs a Suspense boundary (frontend rule 4).
  return (
    <Suspense>
      <Dashboard />
    </Suspense>
  );
}

function Dashboard() {
  const { repos, error, refresh, reload, progress } = useRepos();
  // Read once: the agent keeps the URL in step from here on.
  const params = useSearchParams();
  const restoreConversationId = params.get(CONVERSATION_PARAM);
  const draft = params.get(QUESTION_PARAM) ?? "";

  // The question is in the box now; a reload should not put it back.
  useEffect(() => {
    if (draft) window.history.replaceState(window.history.state, "", withoutQuestion(window.location.href));
  }, [draft]);
  const { turns, submit, decide, openConversation, contextRepoId, setContextRepoId } = useAgent({
    repos,
    reposError: error,
    refresh,
    reload,
    restoreConversationId,
  });

  return (
    <div className="relative isolate flex h-dvh flex-col">
      <AmbientBackground />
      <AppNav
        status={<WorkspaceStatus repos={repos} error={error} />}
        account={<AccountOrb repos={repos} reposError={error} />}
      />

      <main className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto w-full max-w-3xl px-4 py-8 sm:px-6">
          {turns.length === 0 ? (
            <Welcome repos={repos} error={error} onSuggest={submit} />
          ) : (
            <Thread turns={turns} repos={repos ?? []} progress={progress} onPick={setContextRepoId} onDecide={decide} onOpenConversation={openConversation} />
          )}
        </div>
      </main>

      <div className="mx-auto w-full max-w-3xl px-4 pb-[max(1.5rem,env(safe-area-inset-bottom))] pt-2 sm:px-6">
        <PromptBar
          repos={repos ?? []}
          contextRepoId={contextRepoId}
          onContextChange={setContextRepoId}
          onSubmit={submit}
          draft={draft}
        />
      </div>
    </div>
  );
}
