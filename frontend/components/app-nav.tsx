import Link from "next/link";
import Logo from "@/components/logo";

/**
 * App chrome. Feature-agnostic: what the header reports and who is signed in
 * arrive as slots, so this file knows nothing about repositories or sessions.
 */
export default function AppNav({
  status,
  account,
}: {
  status?: React.ReactNode;
  account?: React.ReactNode;
}) {
  return (
    <header className="sticky top-0 z-40 border-b border-white/8 bg-bg/70 backdrop-blur-xl">
      <div className="mx-auto flex w-full max-w-7xl items-center justify-between gap-4 px-6 py-3">
        <Link href="/" aria-label="JustAskRepo home" className="shrink-0">
          <Logo />
        </Link>
        <div className="flex min-w-0 items-center gap-4">
          <span className="min-w-0 truncate text-xs sm:text-sm">{status}</span>
          {account}
        </div>
      </div>
    </header>
  );
}
