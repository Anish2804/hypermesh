import "server-only";
import { connection } from "next/server";

/** Read-only relayer API (crates/hm-relayer). */
const RELAYER_URL = process.env.HM_RELAYER_URL ?? "http://127.0.0.1:18100";

export type IntentStatus = "Open" | "Claimed" | "Settled" | "Refunded" | "Cancelled";

/** Amounts are base units in decimal strings. */
export type Intent = {
  intentId: string;
  status: IntentStatus;
  slashed: boolean;
  user: string;
  inputToken: string;
  inputAmount: string;
  destinationDomain: number;
  outputToken: string;
  minOutputAmount: string;
  outputAmount: string | null;
  recipient: string;
  fillDeadline: number;
  solver: string | null;
  destinationTxRef: string | null;
  openTx: string | null;
  lastTx: string | null;
};

export type IntentList = { chainId: number; escrow: string; intents: Intent[] };

export type IntentResult = { ok: true; data: IntentList } | { ok: false; error: string };

export async function getIntents(): Promise<IntentResult> {
  await connection();
  try {
    const response = await fetch(`${RELAYER_URL}/v1/intents`, { signal: AbortSignal.timeout(5000) });
    if (!response.ok) return { ok: false, error: `HTTP ${response.status}` };
    return { ok: true, data: (await response.json()) as IntentList };
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : "unknown error" };
  }
}
