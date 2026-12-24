import type { Metadata } from "next";
import Link from "next/link";
import { Suspense } from "react";
import { Badge } from "@/components/badge";
import { RefreshButton } from "@/components/refresh-button";
import { ThemeToggle } from "@/components/theme-toggle";
import { getIntents, type Intent } from "@/lib/intents";

export const metadata: Metadata = { title: "Intents" };

/** docs/specs/domains.md */
const domains: Record<number, string> = {
  1001: "Solana localnet",
  1002: "Solana devnet",
  2001: "Sui localnet",
  2002: "Sui testnet",
};

const chains: Record<number, string> = { 31337: "Anvil (local)", 11155111: "Sepolia" };

const columns = ["Intent", "Status", "Destination", "Input", "Minimum output", "Delivered", "Solver", "Fill reference"];

/** What happened, in words. The color only repeats it. */
function describe(intent: Intent): { label: string; token: string } {
  switch (intent.status) {
    case "Open":
      return { label: "Open", token: "status-info" };
    case "Claimed":
      return { label: "Awaiting fill or attestation", token: "status-pending" };
    case "Settled":
      return { label: "Settled", token: "status-filled" };
    case "Refunded":
      return intent.slashed
        ? { label: "Refunded, solver slashed", token: "status-slashed" }
        : { label: "Refunded", token: "status-info" };
    case "Cancelled":
      return { label: "Cancelled", token: "status-failed" };
  }
}

function Hash({ value }: { value: string | null }) {
  if (!value) return <span className="text-subtle">None</span>;
  return (
    <span className="font-mono" title={value}>
      {value.slice(0, 8)}…{value.slice(-6)}
    </span>
  );
}

function cells(intent: Intent) {
  const { label, token } = describe(intent);
  return [
    <Hash key="id" value={intent.intentId} />,
    <Badge key="status" label={label} token={token} />,
    domains[intent.destinationDomain] ?? `Domain ${intent.destinationDomain}`,
    intent.inputAmount,
    intent.minOutputAmount,
    intent.outputAmount ?? (
      <span className="text-subtle">{intent.destinationTxRef ? "Fill rejected" : "None attested"}</span>
    ),
    <Hash key="solver" value={intent.solver} />,
    <Hash key="ref" value={intent.destinationTxRef} />,
  ];
}

async function Intents() {
  const result = await getIntents();
  if (!result.ok) {
    return (
      <div className="rounded-lg border border-border bg-surface-1 p-6">
        <h2 className="font-medium">The relayer can&apos;t be reached</h2>
        <p className="mt-1 mb-4 text-sm text-muted">Intents are read from its API. Start hm-relayer, then retry.</p>
        <RefreshButton label="Retry" />
        <details className="mt-4 text-sm text-muted">
          <summary className="cursor-pointer">Technical detail</summary>
          <code className="font-mono">{result.error}</code>
        </details>
      </div>
    );
  }

  const { chainId, escrow, intents } = result.data;
  return (
    <>
      <div className="mb-4 flex flex-wrap items-center gap-3 text-sm text-muted">
        {chainId === 11155111 ? (
          <Badge label="LIVE TESTNET" token="badge-live" />
        ) : (
          <Badge label="SIMULATED" token="badge-simulated" />
        )}
        <span>
          {intents.length} intents from {chains[chainId] ?? `chain ${chainId}`}, escrow <Hash value={escrow} />. Amounts
          are token base units.
        </span>
        <span className="ml-auto">
          <RefreshButton label="Refresh" />
        </span>
      </div>
      {intents.length === 0 ? (
        <div className="rounded-lg border border-border bg-surface-1 p-6">
          <h2 className="font-medium">No intents yet</h2>
          <p className="mt-1 text-sm text-muted">
            An intent appears here when a user opens one on the escrow, for example with <code>hm open</code>.
          </p>
        </div>
      ) : (
        <table className="block w-full text-sm sm:table sm:border-collapse">
          <thead className="sr-only sm:not-sr-only sm:table-header-group">
            <tr>
              {columns.map((column) => (
                <th key={column} scope="col" className="border-b border-border px-3 py-2 text-left font-medium text-subtle">
                  {column}
                </th>
              ))}
            </tr>
          </thead>
          <tbody className="block sm:table-row-group">
            {intents.map((intent) => (
              <tr
                key={intent.intentId}
                className="mb-3 block rounded-md border border-border bg-surface-1 p-3 sm:table-row sm:border-0 sm:border-b sm:bg-transparent"
              >
                {cells(intent).map((cell, index) => (
                  <td key={columns[index]} className="flex justify-between gap-4 py-1 sm:table-cell sm:px-3 sm:py-2">
                    <span className="text-subtle sm:hidden" aria-hidden="true">
                      {columns[index]}
                    </span>
                    <span>{cell}</span>
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </>
  );
}

export default function IntentsPage() {
  return (
    <div className="mx-auto max-w-7xl px-6 py-10">
      <header className="mb-8 flex items-start justify-between gap-4">
        <div>
          <Link href="/" className="text-sm text-muted hover:text-text">
            ← HyperMesh
          </Link>
          <h1 className="mt-2 font-display text-3xl font-semibold tracking-tight">Intents</h1>
          <p className="mt-1 max-w-2xl text-muted">
            Every intent of the origin escrow, rebuilt from its events. A fill counts once a quorum of attesters has
            signed it.
          </p>
        </div>
        <div className="shrink-0">
          <ThemeToggle />
        </div>
      </header>
      <main>
        <Suspense fallback={<div className="h-96 rounded-lg border border-border bg-surface-1" aria-label="Loading intents" />}>
          <Intents />
        </Suspense>
      </main>
    </div>
  );
}
