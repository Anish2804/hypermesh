"use client";

import { useRouter } from "next/navigation";
import { useTransition } from "react";

export function RefreshButton({ label }: { label: string }) {
  const router = useRouter();
  const [pending, startTransition] = useTransition();
  return (
    <button
      type="button"
      disabled={pending}
      onClick={() => startTransition(() => router.refresh())}
      className="inline-flex min-h-11 items-center rounded-md border border-border-control px-4 text-sm hover:bg-surface-2 disabled:opacity-60"
    >
      {pending ? "Loading…" : label}
    </button>
  );
}
