import Link from "next/link";
import { ThemeToggle } from "@/components/theme-toggle";

const planned = [
  ["Solver arena", "Bonded solvers, fill rates, slashing, and a bad-solver demo that gets rejected."],
  ["Opportunity terminal", "Arbitrage, backrun and liquidation detection simulated with revm on a mainnet fork."],
  ["Pipeline console", "Kafka lag, indexer head lag, reorgs and TimescaleDB ingest, each with its source."],
  ["Backtest viewer", "Out-of-sample equity curves with costs. Backtests are not a promise of returns."],
  ["ML panel", "Slippage, gas-spike and liquidation-risk predictions against honest baselines."],
] as const;

export default function Home() {
  return (
    <div className="mx-auto flex min-h-dvh max-w-5xl flex-col px-6">
      <header className="flex items-center justify-between py-6">
        <span className="font-display text-lg font-semibold tracking-tight">HyperMesh</span>
        <nav className="flex items-center gap-2" aria-label="Primary">
          <Link
            href="/intents"
            className="inline-flex min-h-11 items-center rounded-md px-3 text-muted hover:text-text"
          >
            Intents
          </Link>
          <Link
            href="/design-system"
            className="inline-flex min-h-11 items-center rounded-md px-3 text-muted hover:text-text"
          >
            Design system
          </Link>
          <ThemeToggle />
        </nav>
      </header>

      <main className="flex-1 py-16">
        <p className="mb-4 inline-flex items-center gap-2 rounded-full border border-border px-3 py-1 text-xs text-muted">
          <span className="size-1.5 rounded-full bg-pending" aria-hidden="true" />
          Runs on local chains. Nothing is deployed to a public network yet.
        </p>
        <h1 className="max-w-3xl font-display text-4xl font-semibold tracking-tight text-balance sm:text-5xl">
          Cross-chain intents, settled only against verified fills.
        </h1>
        <p className="mt-6 max-w-2xl text-lg text-muted">
          HyperMesh is an intent-based settlement protocol across Ethereum, Solana and Sui, with a
          low-latency trading engine and a real-time data pipeline. Execution happens only on local forks
          and public testnets.
        </p>

        <h2 className="mt-16 mb-4 text-sm font-medium text-subtle">Planned surfaces</h2>
        <ul className="grid gap-px overflow-hidden rounded-lg border border-border bg-border sm:grid-cols-2 lg:grid-cols-3">
          {planned.map(([title, body]) => (
            <li key={title} className="bg-surface-1 p-5">
              <h3 className="font-medium">{title}</h3>
              <p className="mt-1 text-sm text-muted">{body}</p>
              <p className="mt-3 text-xs text-subtle">Planned</p>
            </li>
          ))}
        </ul>
      </main>

      <footer className="border-t border-border py-6 text-xs text-subtle">
        Open source (MIT). Committee-attested settlement, not trustless. Not audited. Testnets and forks only.
      </footer>
    </div>
  );
}
