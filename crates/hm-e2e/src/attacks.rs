//! Attacks on the origin escrow. Every case is a call that must revert with one specific error.
//!
//! Calls are simulated against the live contracts (`eth_call`), which runs the same code as a
//! transaction. The targets are intents that are really claimed, so nothing but the attacked check
//! can be the reason for the revert.

use std::collections::BTreeMap;

use alloy::network::Ethereum;
use alloy::primitives::{Address, B256, Bytes, FixedBytes, U256};
use alloy::providers::Provider;
use alloy::signers::{SignerSync, local::PrivateKeySigner};
use alloy::sol_types::SolError;
use hm_chains::evm::{Escrow, Intent};
use hm_types::{Fill, IntentEscrow, Origin, SettlementVerifier, SolverRegistry};

use hm_e2e::Res;

/// Results by attack name: (rejected with the expected error, attempted).
pub type Results = BTreeMap<&'static str, (usize, usize)>;

/// Name of a defect and how to put it into a valid fill.
type Defect = (&'static str, fn(&mut Fill));

/// What the attacker controls and knows.
#[derive(Debug)]
pub struct Attacker<'a> {
    /// Sends the calls. Not a registered solver.
    pub escrow: &'a Escrow,
    /// The committee's keys. Only used to build quorums the attacker could have observed, or a
    /// compromised minority.
    pub committee: &'a [PrivateKeySigner],
}

fn sign(origin: &Origin, fill: &Fill, keys: &[&PrivateKeySigner]) -> Res<Vec<Bytes>> {
    let mut keys = keys.to_vec();
    keys.sort_by_key(|key| key.address());
    let digest = origin.fill_digest(fill);
    keys.iter()
        .map(|key| Ok(key.sign_hash_sync(&digest)?.as_bytes().to_vec().into()))
        .collect()
}

/// Selector of the revert, or `None` if the call succeeded.
async fn revert_of<P: Provider, D: alloy::contract::CallDecoder>(
    call: alloy::contract::CallBuilder<P, D, Ethereum>,
) -> Res<Option<FixedBytes<4>>> {
    match call.call().await {
        Ok(_) => Ok(None),
        Err(error) => match error.as_revert_data() {
            Some(data) if data.len() >= 4 => Ok(Some(FixedBytes::from_slice(&data[..4]))),
            _ => Err(error.into()),
        },
    }
}

impl Attacker<'_> {
    fn quorum(&self) -> [&PrivateKeySigner; 2] {
        [&self.committee[0], &self.committee[1]]
    }

    /// Runs every attack against a claimed intent. `valid` is a fill that would settle it, and
    /// `other` is another claimed intent.
    pub async fn claimed(
        &self,
        id: B256,
        intent: &Intent,
        valid: &Fill,
        other: &Intent,
        results: &mut Results,
    ) -> Res<()> {
        let origin = &self.escrow.origin;
        let order = &intent.order;
        let good = sign(origin, valid, &self.quorum())?;
        let change = |f: fn(&mut Fill)| {
            let mut fill = valid.clone();
            f(&mut fill);
            fill
        };
        let settle = |order: &hm_types::Order, fill: Fill, signatures: Vec<Bytes>| {
            let call = self.escrow.contract.settle(order.clone(), fill, signatures);
            revert_of(call)
        };
        let mut check = |name, actual: Option<FixedBytes<4>>, expected: [u8; 4]| {
            let entry = results.entry(name).or_default();
            entry.1 += 1;
            if actual == Some(expected.into()) {
                entry.0 += 1;
            } else {
                tracing::error!(name, intent = %id, ?actual, "attack not rejected as expected");
            }
        };

        // Control: without a defect the call works. Otherwise the cases below would prove nothing.
        if let Some(error) = settle(order, valid.clone(), good.clone()).await? {
            return Err(format!("control settlement of {id} reverted with {error}").into());
        }

        // Compromised minority and outsiders.
        let one = sign(origin, valid, &self.quorum()[..1])?;
        check(
            "compromised minority",
            settle(order, valid.clone(), one.clone()).await?,
            SettlementVerifier::InsufficientSignatures::SELECTOR,
        );
        check(
            "one signature used twice",
            settle(order, valid.clone(), [one.clone(), one].concat()).await?,
            SettlementVerifier::SignersNotSorted::SELECTOR,
        );
        let mut reversed = good.clone();
        reversed.reverse();
        check(
            "unsorted signatures",
            settle(order, valid.clone(), reversed).await?,
            SettlementVerifier::SignersNotSorted::SELECTOR,
        );
        let outsiders = [PrivateKeySigner::random(), PrivateKeySigner::random()];
        let forged = sign(origin, valid, &[&outsiders[0], &outsiders[1]])?;
        check(
            "forged committee",
            settle(order, valid.clone(), forged).await?,
            SettlementVerifier::UnknownSigner::SELECTOR,
        );

        // Signatures over something else.
        let inflated = change(|f| f.outputAmount += 1);
        check(
            "attested amount changed",
            settle(order, inflated, good.clone()).await?,
            SettlementVerifier::UnknownSigner::SELECTOR,
        );
        let other_chain = Origin {
            chain_id: origin.chain_id + 1,
            ..*origin
        };
        let replay = sign(&other_chain, valid, &self.quorum())?;
        check(
            "attestation replayed from another chain",
            settle(order, valid.clone(), replay).await?,
            SettlementVerifier::UnknownSigner::SELECTOR,
        );
        check(
            "attestation replayed on another intent",
            settle(&other.order, valid.clone(), good.clone()).await?,
            IntentEscrow::FillMismatch::SELECTOR,
        );

        // Properly signed fills that don't belong here.
        let elsewhere = change(|f| f.escrow = Address::repeat_byte(0xee));
        let signatures = sign(origin, &elsewhere, &self.quorum())?;
        check(
            "fill for another escrow",
            settle(order, elsewhere, signatures).await?,
            IntentEscrow::FillMismatch::SELECTOR,
        );
        let hijacked = change(|f| f.solver = Address::repeat_byte(0xaa));
        let signatures = sign(origin, &hijacked, &self.quorum())?;
        check(
            "fill by another solver",
            settle(order, hijacked, signatures).await?,
            IntentEscrow::WrongSolver::SELECTOR,
        );
        let defects: [Defect; 5] = [
            ("underfilled", |f| f.outputAmount -= 1),
            ("wrong recipient", |f| f.recipient = B256::repeat_byte(1)),
            ("wrong token", |f| f.outputToken = B256::repeat_byte(1)),
            ("wrong domain", |f| f.destinationDomain += 1),
            ("filled after the deadline", |f| f.fillTimestamp = u64::MAX),
        ];
        for (name, defect) in defects {
            let fill = change(defect);
            let signatures = sign(origin, &fill, &self.quorum())?;
            check(
                name,
                settle(order, fill, signatures).await?,
                IntentEscrow::FillMismatch::SELECTOR,
            );
        }

        // Griefing the solver or the user.
        let report =
            self.escrow
                .contract
                .reportInvalidFill(order.clone(), valid.clone(), good.clone());
        check(
            "slashing a correct fill",
            revert_of(report).await?,
            IntentEscrow::FillMatchesOrder::SELECTOR,
        );
        check(
            "refund before the deadline",
            revert_of(self.escrow.contract.refund(order.clone())).await?,
            IntentEscrow::RefundNotYetAvailable::SELECTOR,
        );
        check(
            "claiming a claimed intent",
            revert_of(self.escrow.contract.claim(order.clone())).await?,
            IntentEscrow::InvalidStatus::SELECTOR,
        );
        let mut altered = order.clone();
        altered.minOutputAmount = 1;
        check(
            "settling an altered order",
            settle(&altered, valid.clone(), good).await?,
            IntentEscrow::InvalidStatus::SELECTOR,
        );
        Ok(())
    }

    /// An open intent claimed by an account without a bond, and settled without a claim.
    pub async fn open(&self, intent: &Intent, fill: &Fill, results: &mut Results) -> Res<()> {
        let order = &intent.order;
        let claim = self.escrow.contract.claim(order.clone());
        let expected = if order.exclusiveSolver.is_zero() {
            SolverRegistry::NotRegistered::SELECTOR
        } else {
            IntentEscrow::NotExclusiveSolver::SELECTOR
        };
        let name = if order.exclusiveSolver.is_zero() {
            "claim without a bond"
        } else {
            "claim of an exclusive intent"
        };
        let signatures = sign(&self.escrow.origin, fill, &self.quorum())?;
        let settle = self
            .escrow
            .contract
            .settle(order.clone(), fill.clone(), signatures);
        for (name, actual, expected) in [
            (name, revert_of(claim).await?, expected),
            (
                "settling an unclaimed intent",
                revert_of(settle).await?,
                IntentEscrow::InvalidStatus::SELECTOR,
            ),
        ] {
            record(results, name, actual, expected);
        }
        Ok(())
    }

    /// Finished intents can't be settled, refunded or opened again.
    pub async fn finished(&self, intent: &Intent, fill: &Fill, results: &mut Results) -> Res<()> {
        let order = &intent.order;
        let signatures = sign(&self.escrow.origin, fill, &self.quorum())?;
        let settle = self
            .escrow
            .contract
            .settle(order.clone(), fill.clone(), signatures);
        let refund = self.escrow.contract.refund(order.clone());
        let reopen = self
            .escrow
            .contract
            .open(order.clone(), Bytes::new())
            .from(order.user);
        for (name, actual, expected) in [
            (
                "second settlement",
                revert_of(settle).await?,
                IntentEscrow::InvalidStatus::SELECTOR,
            ),
            (
                "refund after settlement",
                revert_of(refund).await?,
                IntentEscrow::InvalidStatus::SELECTOR,
            ),
            (
                "opening the same order twice",
                revert_of(reopen).await?,
                IntentEscrow::NonceAlreadyUsed::SELECTOR,
            ),
        ] {
            record(results, name, actual, expected);
        }
        Ok(())
    }
}

/// Counts one attempt.
pub fn record(
    results: &mut Results,
    name: &'static str,
    actual: Option<FixedBytes<4>>,
    expected: [u8; 4],
) {
    let entry = results.entry(name).or_default();
    entry.1 += 1;
    if actual == Some(expected.into()) {
        entry.0 += 1;
    } else {
        tracing::error!(name, ?actual, "attack not rejected as expected");
    }
}

/// A fill that satisfies the order of a claimed (or open) intent.
pub fn valid_fill(origin: &Origin, id: B256, intent: &Intent) -> Fill {
    let order = &intent.order;
    Fill {
        intentId: id,
        escrow: origin.escrow,
        destinationDomain: order.destinationDomain,
        destinationTxRef: B256::repeat_byte(0xf1),
        outputToken: order.outputToken,
        outputAmount: order.minOutputAmount,
        recipient: order.recipient,
        solver: intent.solver.unwrap_or_default(),
        fillTimestamp: order.fillDeadline,
    }
}

/// Sum of `U256`s.
pub fn total(values: impl IntoIterator<Item = U256>) -> U256 {
    values.into_iter().fold(U256::ZERO, |a, b| a + b)
}
