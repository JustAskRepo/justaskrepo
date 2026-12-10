"use client";

import GitHubMark from "@/components/github-mark";
import { githubAppInstallUrl } from "@/lib/api-client";

/**
 * Starts GitHub App installation with a full-page navigation to Axum, which
 * redirects on to GitHub. Same shape as sign-in: the frontend holds no GitHub
 * URL, slug or token of its own.
 */
export default function InstallAppButton({
  label = "Install GitHub App",
  size = "lg",
  className = "",
  repository,
}: {
  label?: string;
  size?: "lg" | "sm";
  className?: string;
  /** `owner/name`: GitHub opens with that account and repository already chosen. */
  repository?: string;
}) {
  const handleInstall = () => {
    window.location.href = githubAppInstallUrl(repository);
  };

  const dims = size === "lg" ? "h-13 px-7 text-base" : "h-9 px-4 text-sm";

  return (
    <button
      type="button"
      onClick={handleInstall}
      className={`group relative inline-flex items-center justify-center gap-2.5 rounded-full font-semibold text-white
        bg-[#161620] ring-1 ring-white/12
        transition-[transform,box-shadow,background-color] duration-300
        hover:-translate-y-0.5 hover:bg-[#1d1d2b] hover:ring-white/25
        active:translate-y-0
        focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent-2
        shadow-[0_10px_30px_-10px_rgba(0,0,0,0.8)]
        shimmer-host ${dims} ${className}`}
    >
      <span className="glow-ring opacity-0 transition-opacity duration-300 group-hover:opacity-70" />
      <GitHubMark className={size === "lg" ? "h-5 w-5" : "h-4 w-4"} />
      <span>{label}</span>
      <svg
        viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round"
        aria-hidden="true"
        className="-mr-1 h-4 w-4 opacity-60 transition-transform duration-300 group-hover:translate-x-1 group-hover:opacity-100"
      >
        <path d="M5 12h14M13 6l6 6-6 6" />
      </svg>
    </button>
  );
}
