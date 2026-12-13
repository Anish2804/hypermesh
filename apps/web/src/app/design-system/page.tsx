import type { Metadata } from "next";
import Link from "next/link";
import { ThemeToggle } from "@/components/theme-toggle";

export const metadata: Metadata = { title: "Design system" };

const groups: { title: string; tokens: string[] }[] = [
  { title: "Surfaces", tokens: ["bg", "surface-1", "surface-2", "surface-3", "border", "border-strong", "border-control"] },
  { title: "Text", tokens: ["text", "text-muted", "text-subtle"] },
  { title: "Interaction", tokens: ["accent", "accent-hover", "focus"] },
  {
    title: "Lifecycle status",
    tokens: ["status-filled", "status-pending", "status-failed", "status-slashed", "status-info"],
  },
  { title: "PnL (always with sign and arrow)", tokens: ["profit", "loss"] },
  { title: "Provenance", tokens: ["badge-live", "badge-simulated", "badge-replay", "badge-backtest"] },
  { title: "Data-viz categorical", tokens: ["viz-1", "viz-2", "viz-3", "viz-4", "viz-5", "viz-6"] },
];

const status = [
  ["Filled", "--hm-status-filled"],
  ["Pending", "--hm-status-pending"],
  ["Failed", "--hm-status-failed"],
  ["Slashed", "--hm-status-slashed"],
] as const;

const provenance = [
  ["LIVE TESTNET", "--hm-badge-live"],
  ["SIMULATED", "--hm-badge-simulated"],
  ["REPLAY", "--hm-badge-replay"],
  ["BACKTEST", "--hm-badge-backtest"],
] as const;

const typeScale = ["3xl", "2xl", "xl", "lg", "md", "sm", "xs"] as const;

function Badge({ label, token }: { label: string; token: string }) {
  return (
    <span
      className="inline-flex items-center gap-1.5 rounded-sm border px-2 py-0.5 text-xs font-medium"
      style={{
        color: `var(${token})`,
        borderColor: `color-mix(in srgb, var(${token}) 40%, transparent)`,
        background: `color-mix(in srgb, var(${token}) 10%, transparent)`,
      }}
    >
      <span className="size-1.5 rounded-full" style={{ background: `var(${token})` }} aria-hidden="true" />
      {label}
    </span>
  );
}

export default function DesignSystemPage() {
  return (
    <div className="mx-auto max-w-5xl px-6 py-10">
      <header className="mb-10 flex items-center justify-between">
        <div>
          <Link href="/" className="text-sm text-muted hover:text-text">
            ← HyperMesh
          </Link>
          <h1 className="mt-2 font-display text-3xl font-semibold tracking-tight">Design system</h1>
          <p className="mt-1 text-muted">
            Tokens from <code className="font-mono text-sm">src/styles/tokens.css</code>. Toggle the theme to
            check both palettes. Reference: docs/design/DESIGN_SYSTEM.md.
          </p>
        </div>
        <ThemeToggle />
      </header>

      <section aria-labelledby="colors" className="space-y-8">
        <h2 id="colors" className="text-lg font-semibold">
          Color
        </h2>
        {groups.map((g) => (
          <div key={g.title}>
            <h3 className="mb-3 text-sm text-subtle">{g.title}</h3>
            <ul className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-6">
              {g.tokens.map((t) => (
                <li key={t} className="overflow-hidden rounded-md border border-border bg-surface-1">
                  <div className="h-12" style={{ background: `var(--hm-${t})` }} />
                  <p className="px-2 py-1.5 font-mono text-xs text-muted">--hm-{t}</p>
                </li>
              ))}
            </ul>
          </div>
        ))}
      </section>

      <section aria-labelledby="badges" className="mt-12 space-y-4">
        <h2 id="badges" className="text-lg font-semibold">
          Status and provenance badges
        </h2>
        <div className="flex flex-wrap gap-2">
          {status.map(([l, t]) => (
            <Badge key={l} label={l} token={t} />
          ))}
        </div>
        <div className="flex flex-wrap gap-2">
          {provenance.map(([l, t]) => (
            <Badge key={l} label={l} token={t} />
          ))}
        </div>
      </section>

      <section aria-labelledby="type" className="mt-12">
        <h2 id="type" className="mb-4 text-lg font-semibold">
          Typography
        </h2>
        <ul className="space-y-3">
          {typeScale.map((s) => (
            <li key={s} className="flex items-baseline gap-6">
              <span className="w-12 font-mono text-xs text-subtle">{s}</span>
              <span
                className={s === "3xl" || s === "2xl" ? "font-display font-semibold tracking-tight" : ""}
                style={{ fontSize: `var(--hm-text-${s})` }}
              >
                Settled against verified fills
              </span>
            </li>
          ))}
          <li className="flex items-baseline gap-6">
            <span className="w-12 font-mono text-xs text-subtle">mono</span>
            <span className="num font-mono">0123456789 0x0000…0000</span>
          </li>
        </ul>
      </section>

      <section aria-labelledby="space" className="mt-12">
        <h2 id="space" className="mb-4 text-lg font-semibold">
          Spacing and radius
        </h2>
        <ul className="space-y-2">
          {[1, 2, 3, 4, 6, 8, 12, 16].map((n) => (
            <li key={n} className="flex items-center gap-4">
              <span className="w-24 font-mono text-xs text-subtle">--hm-space-{n}</span>
              <span className="h-3 rounded-sm bg-accent" style={{ width: `var(--hm-space-${n})` }} />
            </li>
          ))}
        </ul>
        <div className="mt-6 flex gap-4">
          {["sm", "md", "lg", "full"].map((r) => (
            <div
              key={r}
              className="flex size-16 items-center justify-center border border-border-strong bg-surface-2 font-mono text-xs text-muted"
              style={{ borderRadius: `var(--hm-radius-${r})` }}
            >
              {r}
            </div>
          ))}
        </div>
      </section>
    </div>
  );
}
