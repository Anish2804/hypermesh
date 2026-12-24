//! Shared by the local end-to-end run (`hm-e2e`) and the testnet run (`hm-testnet`).

pub mod deploy;

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use alloy::providers::Provider;
use hm_chains::evm::{Escrow, IntentBook};
use hm_types::Status;

/// Errors end the run, so they only need to be readable.
pub type Error = Box<dyn std::error::Error + Send + Sync>;
/// Result with [`Error`].
pub type Res<T> = Result<T, Error>;

/// Wall clock in Unix seconds.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Nearest-rank percentile of non-empty, sorted samples. Rounds the rank up, so that a small sample
/// doesn't hide its slowest values.
fn percentile(sorted: &[u64], percent: usize) -> u64 {
    sorted[(sorted.len() * percent).div_ceil(100).max(1) - 1]
}

/// Median and 95th percentile of open-to-settled time, from block timestamps.
pub async fn latencies(escrow: &Escrow, book: &IntentBook) -> Res<BTreeMap<u64, (u64, u64)>> {
    let provider = escrow.contract.provider();
    let mut samples: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for intent in book.intents.values() {
        let (Status::Settled, Some(open), Some(last)) =
            (intent.status, intent.open_tx, intent.last_tx)
        else {
            continue;
        };
        let mut times = [0; 2];
        for (time, tx) in times.iter_mut().zip([open, last]) {
            let receipt = provider.get_transaction_receipt(tx).await?;
            let number = receipt.and_then(|r| r.block_number).ok_or("no receipt")?;
            let block = provider.get_block_by_number(number.into()).await?;
            *time = block.ok_or("no block")?.header.timestamp;
        }
        let domain = intent.order.destinationDomain;
        samples
            .entry(domain)
            .or_default()
            .push(times[1].saturating_sub(times[0]));
    }
    Ok(samples
        .into_iter()
        .map(|(domain, mut s)| {
            s.sort_unstable();
            (domain, (percentile(&s, 50), percentile(&s, 95)))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::percentile;

    #[test]
    fn percentile_is_nearest_rank() {
        let ten: Vec<u64> = (1..=10).collect();
        assert_eq!((percentile(&ten, 50), percentile(&ten, 95)), (5, 10));
        let hundred: Vec<u64> = (1..=100).collect();
        assert_eq!(
            (percentile(&hundred, 50), percentile(&hundred, 95)),
            (50, 95)
        );
        assert_eq!(percentile(&[7], 95), 7);
    }
}
