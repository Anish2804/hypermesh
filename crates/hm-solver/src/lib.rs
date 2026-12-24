//! `hm-solver`: reference solver.
//!
//! Each pass claims acceptable intents, then fills the ones it has claimed. Fills are driven by the
//! claims visible on the origin chain, not by memory, so a restarted solver finishes what it
//! started, and a claim lost to a reorg is never paid for.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use alloy::primitives::{Address, B256, U256, keccak256};
use alloy::signers::local::PrivateKeySigner;
use futures::stream::{self, StreamExt};
use hm_chains::evm::{Escrow, Intent, IntentBook, confirm, submit};
use hm_chains::{FillRequest, Filler, Result};
use hm_types::{Order, Status};

/// Fills in flight at the same time.
const PARALLEL_FILLS: usize = 8;

/// How the solver treats intents it has claimed. Everything except `Honest` exists to exercise the
/// slashing paths on test networks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Behaviour {
    /// Delivers exactly what the order asks for.
    Honest,
    /// Delivers one unit less than the minimum.
    Underfill,
    /// Pays an unrelated account.
    WrongRecipient,
    /// Claims and never fills.
    Vanish,
    /// Fills after the deadline.
    Late,
}

/// An exchange the solver offers.
#[derive(Debug, Clone, Copy)]
pub struct Quote {
    /// Origin token it accepts.
    pub input_token: Address,
    /// Destination token it delivers.
    pub output_token: B256,
    /// It delivers at most `input * numerator / denominator` base units.
    pub numerator: u64,
    /// See `numerator`.
    pub denominator: u64,
}

impl Quote {
    fn accepts(&self, order: &Order) -> bool {
        // Cross-multiplied, so nothing is rounded.
        let input = order.inputAmount.checked_mul(U256::from(self.numerator));
        let output = U256::from(order.minOutputAmount) * U256::from(self.denominator);
        order.inputToken == self.input_token
            && order.outputToken == self.output_token
            // An overflowing input is absurdly generous, which is a reason to stay away.
            && input.is_some_and(|input| output <= input)
    }
}

/// Solver settings.
#[derive(Debug, Clone)]
pub struct Policy {
    /// Exchanges on offer.
    pub quotes: Vec<Quote>,
    /// Doesn't claim an intent with less time left than this.
    pub min_time_to_claim: Duration,
    /// Doesn't start a fill with less time left than this; a late fill loses output and bond.
    pub min_time_to_fill: Duration,
    /// See [`Behaviour`].
    pub behaviour: Behaviour,
}

impl Policy {
    /// Whether to claim `order` at time `now`.
    pub fn accepts(&self, order: &Order, me: Address, now: u64) -> bool {
        (order.exclusiveSolver.is_zero() || order.exclusiveSolver == me)
            && order.fillDeadline >= now.saturating_add(self.min_time_to_claim.as_secs())
            && self.quotes.iter().any(|quote| quote.accepts(order))
    }

    /// What to deliver for a claimed order at time `now`, if anything.
    pub fn delivery(&self, id: B256, order: &Order, now: u64) -> Option<FillRequest> {
        let honest = FillRequest {
            intent_id: id,
            output_token: order.outputToken,
            amount: order.minOutputAmount,
            recipient: order.recipient,
        };
        let in_time = now.saturating_add(self.min_time_to_fill.as_secs()) <= order.fillDeadline;
        match self.behaviour {
            Behaviour::Vanish => None,
            // Destination clocks lag by a few seconds.
            Behaviour::Late => (now > order.fillDeadline.saturating_add(10)).then_some(honest),
            _ if !in_time => None,
            Behaviour::Honest => Some(honest),
            Behaviour::Underfill => Some(FillRequest {
                amount: order.minOutputAmount.saturating_sub(1).max(1),
                ..honest
            }),
            Behaviour::WrongRecipient => Some(FillRequest {
                recipient: keccak256(order.recipient),
                ..honest
            }),
        }
    }
}

/// Transactions sent in one pass.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Intents claimed.
    pub claims: usize,
    /// Fills delivered.
    pub fills: usize,
}

/// See the crate documentation.
#[derive(Debug)]
pub struct Solver {
    escrow: Escrow,
    book: IntentBook,
    key: PrivateKeySigner,
    fillers: BTreeMap<u64, Filler>,
    policy: Policy,
}

impl Solver {
    /// `key` must be the key `escrow`'s provider signs with.
    pub fn new(
        escrow: Escrow,
        book: IntentBook,
        key: PrivateKeySigner,
        fillers: BTreeMap<u64, Filler>,
        policy: Policy,
    ) -> Self {
        Self {
            escrow,
            book,
            key,
            fillers,
            policy,
        }
    }

    /// One pass: claim, then fill. A problem with one intent never blocks the others.
    pub async fn tick(&mut self) -> Result<Progress> {
        self.book.sync(&self.escrow).await?;
        let me = self.key.address();
        // The later of both clocks: being early is the safe direction for every deadline check.
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let now = self.escrow.head().await?.1.max(wall);
        let mut progress = Progress::default();

        let mut claims = Vec::new();
        for (id, intent) in &self.book.intents {
            if intent.status != Status::Open || !self.wants(&intent.order, me, now) {
                continue;
            }
            match submit(self.escrow.contract.claim(intent.order.clone())).await {
                Ok(pending) => claims.push(confirm(pending)),
                Err(error) => tracing::info!(intent = %id, %error, "claim lost"),
            }
        }
        for result in futures::future::join_all(claims).await {
            match result {
                Ok(_) => progress.claims += 1,
                Err(error) => tracing::info!(%error, "claim lost"),
            }
        }

        let mine = |i: &Intent| i.status == Status::Claimed && i.solver == Some(me);
        let mut deliveries = Vec::new();
        for (id, intent) in self.book.intents.iter().filter(|(_, i)| mine(i)) {
            deliveries.push(self.deliver(*id, &intent.order, now));
        }
        progress.fills = stream::iter(deliveries)
            .buffer_unordered(PARALLEL_FILLS)
            .filter(|&delivered| async move { delivered })
            .count()
            .await;
        Ok(progress)
    }

    /// Runs forever. Errors are logged and retried on the next pass.
    pub async fn run(&mut self, interval: Duration) {
        loop {
            if let Err(error) = self.tick().await {
                tracing::warn!(%error, "pass failed");
            }
            tokio::time::sleep(interval).await;
        }
    }

    fn wants(&self, order: &Order, me: Address, now: u64) -> bool {
        self.policy.accepts(order, me, now)
            && self
                .fillers
                .get(&order.destinationDomain)
                .is_some_and(|filler| filler.supports(order.outputToken))
    }

    async fn deliver(&self, id: B256, order: &Order, now: u64) -> bool {
        let (Some(filler), Some(request)) = (
            self.fillers.get(&order.destinationDomain),
            self.policy.delivery(id, order, now),
        ) else {
            return false;
        };
        // Checked first so that a normal wait for settlement doesn't produce failing transactions.
        // The write-once record is what actually prevents paying twice.
        let result = match filler.already_filled(id, self.key.address()).await {
            Ok(true) => return false,
            Ok(false) => filler.fill(&request, &self.key).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                tracing::info!(intent = %id, amount = request.amount, "filled");
                true
            }
            Err(error) => {
                tracing::warn!(intent = %id, %error, "fill failed");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: Address = Address::repeat_byte(1);

    fn order() -> Order {
        Order {
            user: Address::repeat_byte(9),
            inputToken: Address::repeat_byte(2),
            inputAmount: U256::from(1_000),
            destinationDomain: 1001,
            outputToken: B256::repeat_byte(3),
            minOutputAmount: 990,
            recipient: B256::repeat_byte(4),
            exclusiveSolver: Address::ZERO,
            nonce: U256::ZERO,
            openDeadline: 1_000,
            fillDeadline: 1_000,
        }
    }

    fn policy(behaviour: Behaviour) -> Policy {
        Policy {
            quotes: vec![Quote {
                input_token: Address::repeat_byte(2),
                output_token: B256::repeat_byte(3),
                numerator: 99,
                denominator: 100,
            }],
            min_time_to_claim: Duration::from_secs(60),
            min_time_to_fill: Duration::from_secs(20),
            behaviour,
        }
    }

    #[test]
    fn claims_only_profitable_supported_and_timely_orders() {
        let p = policy(Behaviour::Honest);
        assert!(p.accepts(&order(), ME, 940));
        assert!(!p.accepts(&order(), ME, 941), "too little time");
        let rejected = |change: fn(&mut Order)| {
            let mut o = order();
            change(&mut o);
            !p.accepts(&o, ME, 0)
        };
        assert!(rejected(|o| o.minOutputAmount = 991), "price");
        assert!(rejected(|o| o.inputToken = Address::ZERO));
        assert!(rejected(|o| o.outputToken = B256::ZERO));
        assert!(rejected(|o| o.exclusiveSolver = Address::repeat_byte(7)));
        assert!(rejected(|o| o.inputAmount = U256::MAX));
        assert!(!rejected(|o| o.exclusiveSolver = ME));
    }

    #[test]
    fn honest_delivery_matches_the_order_and_respects_the_deadline() {
        let p = policy(Behaviour::Honest);
        let fill = p.delivery(B256::ZERO, &order(), 980);
        assert!(fill.is_some_and(|f| f.amount == 990 && f.recipient == B256::repeat_byte(4)));
        assert!(p.delivery(B256::ZERO, &order(), 981).is_none());
    }

    #[test]
    fn bad_modes_break_exactly_one_term() {
        let deliver = |b, now| policy(b).delivery(B256::ZERO, &order(), now);
        assert!(deliver(Behaviour::Underfill, 0).is_some_and(|f| f.amount == 989));
        assert!(
            deliver(Behaviour::WrongRecipient, 0)
                .is_some_and(|f| f.amount == 990 && f.recipient != order().recipient)
        );
        assert!(deliver(Behaviour::Vanish, 0).is_none());
        assert!(deliver(Behaviour::Late, 1_010).is_none());
        assert!(deliver(Behaviour::Late, 1_011).is_some());
    }
}
