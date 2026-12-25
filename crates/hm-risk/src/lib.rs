//! `hm-risk`: decides whether a simulated trade may be sent. Every trade goes through
//! [`Risk::check`], and every result comes back through [`Risk::record`].
#![deny(clippy::float_arithmetic)]

use std::path::PathBuf;

use alloy::primitives::U256;

/// Limits of a searcher. Amounts are in base units of the profit token.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Largest amount to borrow for one trade.
    pub max_input: U256,
    /// Least profit after gas.
    pub min_net_profit: U256,
    /// Highest base fee to trade at, in wei.
    pub max_base_fee: u128,
    /// Gas that failed trades may burn in total before trading stops.
    pub max_loss: U256,
    /// Failed trades in a row before trading stops.
    pub max_failures: u32,
    /// Trading stops while this file exists.
    pub kill_file: Option<PathBuf>,
}

/// A trade after simulation.
#[derive(Debug, Clone, Copy)]
pub struct Proposal {
    /// Amount to borrow.
    pub input: U256,
    /// Simulated profit before gas.
    pub gross_profit: U256,
    /// Expected gas cost in the profit token.
    pub gas_cost: U256,
    /// Base fee in wei.
    pub base_fee: u128,
}

/// Why a trade may not be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// The operator stopped trading.
    #[error("the kill file exists")]
    Killed,
    /// Too many failures in a row. Needs a restart by the operator.
    #[error("too many failed trades in a row")]
    Failures,
    /// Too much lost. Needs a restart by the operator.
    #[error("the loss limit is reached")]
    Losses,
    /// Above [`Limits::max_input`].
    #[error("the trade is too large")]
    Size,
    /// Above [`Limits::max_base_fee`].
    #[error("gas is too expensive")]
    BaseFee,
    /// Below [`Limits::min_net_profit`].
    #[error("not enough profit after gas")]
    Profit,
}

/// Limits and what happened so far.
#[derive(Debug, Clone)]
pub struct Risk {
    limits: Limits,
    lost: U256,
    failures: u32,
}

impl Risk {
    /// Nothing traded yet.
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            lost: U256::ZERO,
            failures: 0,
        }
    }

    /// Net profit if the trade may be sent.
    pub fn check(&self, trade: &Proposal) -> Result<U256, Refusal> {
        let limits = &self.limits;
        // An unreadable path counts as an existing kill file.
        if let Some(file) = &limits.kill_file
            && file.try_exists().unwrap_or(true)
        {
            return Err(Refusal::Killed);
        }
        if self.failures >= limits.max_failures {
            return Err(Refusal::Failures);
        }
        // What this trade would lose if it failed counts already.
        if self.lost.saturating_add(trade.gas_cost) > limits.max_loss {
            return Err(Refusal::Losses);
        }
        if trade.input > limits.max_input {
            return Err(Refusal::Size);
        }
        if trade.base_fee > limits.max_base_fee {
            return Err(Refusal::BaseFee);
        }
        trade
            .gross_profit
            .checked_sub(trade.gas_cost)
            .filter(|net| *net >= limits.min_net_profit && !net.is_zero())
            .ok_or(Refusal::Profit)
    }

    /// Records a finished trade: `None` if it succeeded, or the gas it burned.
    pub fn record(&mut self, burned: Option<U256>) {
        match burned {
            None => self.failures = 0,
            Some(gas) => {
                self.failures = self.failures.saturating_add(1);
                self.lost = self.lost.saturating_add(gas);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn risk() -> Risk {
        Risk::new(Limits {
            max_input: U256::from(1_000),
            min_net_profit: U256::from(10),
            max_base_fee: 50,
            max_loss: U256::from(100),
            max_failures: 3,
            kill_file: None,
        })
    }

    fn trade() -> Proposal {
        Proposal {
            input: U256::from(1_000),
            gross_profit: U256::from(30),
            gas_cost: U256::from(20),
            base_fee: 50,
        }
    }

    #[test]
    fn limits_are_inclusive_and_each_one_refuses() {
        assert_eq!(risk().check(&trade()), Ok(U256::from(10)));
        let refused = |change: fn(&mut Proposal)| {
            let mut trade = trade();
            change(&mut trade);
            risk().check(&trade).unwrap_err()
        };
        assert_eq!(refused(|t| t.input += U256::ONE), Refusal::Size);
        assert_eq!(refused(|t| t.base_fee += 1), Refusal::BaseFee);
        assert_eq!(refused(|t| t.gross_profit -= U256::ONE), Refusal::Profit);
        assert_eq!(refused(|t| t.gross_profit = U256::ZERO), Refusal::Profit);
        assert_eq!(refused(|t| t.gas_cost = U256::from(101)), Refusal::Losses);
    }

    #[test]
    fn failures_in_a_row_stop_trading_for_good() {
        let mut risk = risk();
        for _ in 0..2 {
            risk.record(Some(U256::ONE));
        }
        risk.record(None);
        for _ in 0..2 {
            risk.record(Some(U256::ONE));
        }
        assert!(risk.check(&trade()).is_ok());
        risk.record(Some(U256::ONE));
        assert_eq!(risk.check(&trade()), Err(Refusal::Failures));
    }

    #[test]
    fn losses_add_up_across_successes() {
        let mut risk = risk();
        for _ in 0..3 {
            risk.record(Some(U256::from(27)));
            risk.record(None);
        }
        // 81 lost, and this trade could lose another 20.
        assert_eq!(risk.check(&trade()), Err(Refusal::Losses));
    }

    #[test]
    fn kill_file_stops_trading_while_it_exists() {
        let mut limits = risk().limits;
        limits.kill_file = Some(env!("CARGO_MANIFEST_DIR").into());
        assert_eq!(
            Risk::new(limits.clone()).check(&trade()),
            Err(Refusal::Killed)
        );
        limits.kill_file = Some(concat!(env!("CARGO_MANIFEST_DIR"), "/no-such-file").into());
        assert!(Risk::new(limits).check(&trade()).is_ok());
    }
}
