//! Solana source: fills of the `intent_filler` program, read at finality.
//!
//! Fills come from the fill record accounts and not from the program's logs, because nodes cut off
//! long logs and a transaction can use that to hide an event. Records never change.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use hm_chains::solana::{SolanaReader, discriminator};
use hm_chains::{ChainError, Result};
use hm_stream::link::Hash;
use hm_stream::now_ms;
use hm_stream::proto::{Event, IntentFilled, event::Body};
use hm_types::ObservedFill;
use serde_json::{Value, json};
use solana_pubkey::Pubkey;

use crate::{Found, HEARTBEAT_MS, Source, Step, progress};

/// Page size of `getSignaturesForAddress`, its maximum.
const PAGE: usize = 1_000;
/// Position of the record in the accounts of `fill`.
const RECORD_ACCOUNT: usize = 5;

/// Follows the fill program on one cluster.
#[derive(Debug)]
pub struct SolanaSource {
    reader: SolanaReader,
    chain: String,
    start: u64,
    published: AtomicU64,
}

fn malformed(what: &str) -> ChainError {
    ChainError::Data(format!("solana: {what}"))
}

/// The event of a fill, on either destination.
pub(crate) fn filled(fill: &ObservedFill) -> Body {
    Body::IntentFilled(IntentFilled {
        intent_id: fill.intent_id.to_vec(),
        solver: fill.solver.to_vec(),
        output_token: fill.output_token.to_vec(),
        output_amount: fill.output_amount,
        recipient: fill.recipient.to_vec(),
        fill_timestamp: fill.timestamp,
        destination_tx_ref: fill.tx_ref.to_vec(),
    })
}

impl SolanaSource {
    /// Follows `reader.program` from slot `start` on. `domain` is the HyperMesh domain id.
    pub fn new(reader: SolanaReader, domain: u64, start: u64) -> Self {
        Self {
            reader,
            chain: format!("solana-{domain}"),
            start,
            published: AtomicU64::new(0),
        }
    }

    /// Successful transactions of the program in `from..=head`, oldest first, by slot.
    async fn signatures(&self, from: u64, head: u64) -> Result<BTreeMap<u64, Vec<String>>> {
        let program = self.reader.program.to_string();
        let mut newest_first: Vec<(u64, String)> = Vec::new();
        let mut before: Option<String> = None;
        loop {
            let mut options =
                json!({"limit": PAGE, "commitment": "finalized", "minContextSlot": head});
            if let Some(signature) = &before {
                options["before"] = json!(signature);
            }
            let page = self
                .reader
                .rpc
                .call("getSignaturesForAddress", json!([program, options]))
                .await?;
            let page = page.as_array().ok_or_else(|| malformed("signatures"))?;
            let mut done = page.len() < PAGE;
            for entry in page {
                let slot = entry["slot"].as_u64().ok_or_else(|| malformed("slot"))?;
                let signature = entry["signature"]
                    .as_str()
                    .ok_or_else(|| malformed("signature"))?;
                before = Some(signature.to_owned());
                if slot < from {
                    done = true;
                    break;
                }
                if slot <= head && entry["err"].is_null() {
                    newest_first.push((slot, signature.to_owned()));
                }
            }
            if done {
                break;
            }
        }
        let mut by_slot: BTreeMap<u64, Vec<String>> = BTreeMap::new();
        for (slot, signature) in newest_first.into_iter().rev() {
            by_slot.entry(slot).or_default().push(signature);
        }
        Ok(by_slot)
    }

    /// The fills made by one transaction.
    async fn fills(&self, signature: &str) -> Result<Vec<ObservedFill>> {
        let options = json!({
            "encoding": "json", "commitment": "finalized", "maxSupportedTransactionVersion": 0
        });
        let tx = self
            .reader
            .rpc
            .call("getTransaction", json!([signature, options]))
            .await?;
        if tx.is_null() {
            return Err(malformed("a listed transaction is missing"));
        }
        let mut fills = Vec::new();
        for record in record_accounts(&tx, &self.reader.program)? {
            let fill = self.reader.record(&record).await?;
            fills.push(fill.ok_or_else(|| malformed("fill without a record"))?);
        }
        Ok(fills)
    }

    /// Hash and time of a finalized slot, `None` if it has no block.
    async fn block(&self, slot: u64) -> Result<Option<(Hash, u64)>> {
        let options = json!({
            "transactionDetails": "none", "rewards": false, "commitment": "finalized",
            "maxSupportedTransactionVersion": 0
        });
        let block = match self
            .reader
            .rpc
            .call("getBlock", json!([slot, options]))
            .await
        {
            // Skipped slots.
            Err(ChainError::Rpc(m)) if m.contains("-32007") || m.contains("-32009") => {
                return Ok(None);
            }
            other => other?,
        };
        if block.is_null() {
            return Ok(None);
        }
        let hash: Pubkey = block["blockhash"]
            .as_str()
            .and_then(|h| h.parse().ok())
            .ok_or_else(|| malformed("blockhash"))?;
        let seconds = block["blockTime"]
            .as_u64()
            .ok_or_else(|| malformed("block time"))?;
        Ok(Some((hash.to_bytes(), seconds.saturating_mul(1_000))))
    }

    async fn found(&self, slot: u64, signatures: &[String]) -> Result<Found> {
        let mut events = Vec::new();
        for signature in signatures {
            let tx = bs58::decode(signature)
                .into_vec()
                .map_err(|_| malformed("signature"))?;
            for fill in self.fills(signature).await? {
                events.push(Event {
                    index: u32::try_from(events.len()).map_err(|_| malformed("event count"))?,
                    tx: tx.clone(),
                    emitter: self.reader.program.to_bytes().to_vec(),
                    body: Some(filled(&fill)),
                });
            }
        }
        let (hash, timestamp_ms) = self
            .block(slot)
            .await?
            .ok_or_else(|| malformed("finalized slot without a block"))?;
        Ok(Found {
            number: slot,
            hash,
            timestamp_ms,
            events,
        })
    }
}

impl Source for SolanaSource {
    fn chain(&self) -> &str {
        &self.chain
    }

    fn start(&self) -> u64 {
        self.start
    }

    async fn next(&self, tip: Option<(u64, Hash)>) -> Result<Step> {
        let options = json!([{"commitment": "finalized"}]);
        let head = self
            .reader
            .rpc
            .call("getSlot", options)
            .await?
            .as_u64()
            .ok_or_else(|| malformed("slot"))?;
        let from = tip.map_or(self.start, |(slot, _)| slot + 1);
        if head < from {
            return Ok(Step::Idle);
        }
        let mut slots = self.signatures(from, head).await?;
        let now = now_ms();
        let quiet = now.saturating_sub(self.published.load(Ordering::Relaxed)) < HEARTBEAT_MS;
        if slots.is_empty() && quiet {
            return Ok(Step::Idle);
        }
        slots.entry(head).or_default();
        // One at a time: public nodes limit each method to a few calls per second.
        let blocks = progress(1, slots.iter().map(|(slot, sigs)| self.found(*slot, sigs))).await?;
        self.published.store(now, Ordering::Relaxed);
        Ok(Step::Blocks(blocks))
    }

    async fn hash(&self, number: u64) -> Result<Option<Hash>> {
        Ok(self.block(number).await?.map(|(hash, _)| hash))
    }
}

/// Record accounts of all `fill` instructions of `program`, also those called by other programs, in
/// execution order.
fn record_accounts(tx: &Value, program: &Pubkey) -> Result<Vec<Pubkey>> {
    let message = &tx["transaction"]["message"];
    let mut keys: Vec<Pubkey> = Vec::new();
    // Order fixed by the runtime: static keys, then looked-up writable and read-only ones.
    let loaded = &tx["meta"]["loadedAddresses"];
    for list in [
        &message["accountKeys"],
        &loaded["writable"],
        &loaded["readonly"],
    ] {
        for key in list.as_array().into_iter().flatten() {
            let key = key.as_str().and_then(|k| k.parse().ok());
            keys.push(key.ok_or_else(|| malformed("account key"))?);
        }
    }
    let key_at = |index: &Value| {
        index
            .as_u64()
            .and_then(|i| keys.get(usize::try_from(i).ok()?))
            .copied()
            .ok_or_else(|| malformed("account index"))
    };
    let mut records = Vec::new();
    let mut visit = |instruction: &Value| -> Result<()> {
        if key_at(&instruction["programIdIndex"])? != *program {
            return Ok(());
        }
        let data = instruction["data"].as_str().unwrap_or_default();
        let data = bs58::decode(data)
            .into_vec()
            .map_err(|_| malformed("instruction data"))?;
        if data.starts_with(&discriminator("global:fill")) {
            records.push(key_at(&instruction["accounts"][RECORD_ACCOUNT])?);
        }
        Ok(())
    };
    let outer = message["instructions"]
        .as_array()
        .ok_or_else(|| malformed("instructions"))?;
    for (index, instruction) in outer.iter().enumerate() {
        visit(instruction)?;
        for group in tx["meta"]["innerInstructions"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if group["index"].as_u64() == Some(index as u64) {
                for inner in group["instructions"].as_array().into_iter().flatten() {
                    visit(inner)?;
                }
            }
        }
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn key(byte: u8) -> String {
        Pubkey::new_from_array([byte; 32]).to_string()
    }

    #[test]
    fn finds_fills_of_direct_and_nested_calls() {
        let fill = bs58::encode(discriminator("global:fill")).into_string();
        let other = bs58::encode([1u8; 8]).into_string();
        // Program is key 7; keys 8 and 9 come from a lookup table.
        let keys: Vec<_> = (0..8).map(key).collect();
        let tx = json!({
            "transaction": {"message": {"accountKeys": keys, "instructions": [
                {"programIdIndex": 6, "accounts": [], "data": fill},
                {"programIdIndex": 7, "accounts": [0, 1, 2, 3, 4, 5], "data": fill},
                {"programIdIndex": 7, "accounts": [], "data": other},
            ]}},
            "meta": {
                "loadedAddresses": {"writable": [key(8)], "readonly": [key(9)]},
                "innerInstructions": [{"index": 0, "instructions": [
                    {"programIdIndex": 7, "accounts": [0, 1, 2, 3, 4, 8], "data": fill},
                ]}],
            },
        });
        let program = Pubkey::new_from_array([7; 32]);
        let records = record_accounts(&tx, &program).unwrap();
        assert_eq!(records, [8, 5].map(|b| Pubkey::new_from_array([b; 32])));
    }

    #[test]
    fn a_missing_account_is_an_error_and_not_a_skipped_fill() {
        let fill = bs58::encode(discriminator("global:fill")).into_string();
        let tx = json!({"transaction": {"message": {
            "accountKeys": [key(7)],
            "instructions": [{"programIdIndex": 0, "accounts": [0], "data": fill}],
        }}});
        assert!(record_accounts(&tx, &Pubkey::new_from_array([7; 32])).is_err());
    }
}
