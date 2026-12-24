//! `hm-relayer`: moves claimed intents to their terminal state.
//!
//! The relayer is not trusted. It can only submit what the committee signed, and anyone else can
//! run one. It keeps no state of its own: intents come from the escrow's events and fills from the
//! attesters, so it can be killed at any point and restarted.

pub mod quorum;

use std::sync::Arc;
use std::time::Duration;

use alloy::primitives::{Address, B256};
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use futures::stream::{self, StreamExt};
use hm_attester::AttestRequest;
use hm_chains::evm::{Escrow, Intent, IntentBook, confirm, submit};
use hm_chains::{ChainError, Result};
use hm_types::{Attestation, Origin, SettlementVerifier, Status};
use quorum::{Committee, Quorum, find_quorum};
use tokio::sync::RwLock;

/// Intents whose attestations are fetched at the same time.
const PARALLEL_INTENTS: usize = 16;
const ATTESTER_TIMEOUT: Duration = Duration::from_secs(10);

/// Intents shared between the relayer loop and its read-only API.
pub type SharedBook = Arc<RwLock<IntentBook>>;

/// Transactions sent in one pass.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Fills submitted through `settle` or `reportInvalidFill`.
    pub fills: usize,
    /// Expired intents refunded.
    pub refunds: usize,
}

/// See the crate documentation.
#[derive(Debug)]
pub struct Relayer {
    escrow: Escrow,
    book: SharedBook,
    attesters: Vec<String>,
    http: reqwest::Client,
}

impl Relayer {
    /// `attesters` are base URLs of attester services.
    pub fn new(escrow: Escrow, book: IntentBook, attesters: Vec<String>) -> Self {
        Self {
            escrow,
            book: Arc::new(RwLock::new(book)),
            attesters,
            http: reqwest::Client::new(),
        }
    }

    /// Live view for [`router`].
    pub fn book(&self) -> SharedBook {
        self.book.clone()
    }

    /// One pass over all intents. A problem with one intent never blocks the others.
    pub async fn tick(&self) -> Result<Progress> {
        self.book.write().await.sync(&self.escrow).await?;
        let (_, now) = self.escrow.head().await?;
        let live: Vec<(B256, Intent)> = self
            .book
            .read()
            .await
            .intents
            .iter()
            .filter(|(_, i)| matches!(i.status, Status::Open | Status::Claimed))
            .map(|(id, i)| (*id, i.clone()))
            .collect();
        let committee = self.committee().await?;

        let committee = &committee;
        let ready: Vec<_> = stream::iter(live)
            .map(|(id, intent)| async move {
                let quorum = match intent.solver {
                    Some(solver) => self.collect(id, &intent, solver, committee).await,
                    None => None,
                };
                (id, intent, quorum)
            })
            .buffer_unordered(PARALLEL_INTENTS)
            .collect()
            .await;

        let mut submitted = Vec::new();
        for (id, intent, quorum) in ready {
            let deadline = intent.order.fillDeadline;
            let expired = match intent.status {
                Status::Claimed => now > deadline.saturating_add(self.escrow.grace),
                _ => now > deadline,
            };
            // An attested fill always wins over a refund.
            let (is_fill, result) = if let Some(q) = quorum {
                let sent = self
                    .escrow
                    .submit_fill(&intent.order, &q.fill, q.signatures);
                (true, sent.await)
            } else if expired {
                let refund = self.escrow.contract.refund(intent.order.clone());
                (false, submit(refund).await)
            } else {
                continue;
            };
            submitted.push(async move {
                let result = match result {
                    Ok(pending) => confirm(pending).await,
                    Err(error) => Err(error),
                };
                (id, is_fill, result)
            });
        }

        let mut progress = Progress::default();
        for (id, is_fill, result) in futures::future::join_all(submitted).await {
            match result {
                Ok(tx) => {
                    let counter = if is_fill {
                        &mut progress.fills
                    } else {
                        &mut progress.refunds
                    };
                    *counter += 1;
                    tracing::info!(intent = %id, %tx, "done");
                }
                // Usually another relayer was faster; the next sync shows the new status.
                Err(error) => tracing::warn!(intent = %id, %error, "not done"),
            }
        }
        Ok(progress)
    }

    /// Runs forever. Errors are logged and retried on the next pass.
    pub async fn run(&self, interval: Duration) {
        loop {
            if let Err(error) = self.tick().await {
                tracing::warn!(%error, "pass failed");
            }
            tokio::time::sleep(interval).await;
        }
    }

    /// Read on every pass, because the committee can rotate.
    async fn committee(&self) -> Result<Committee> {
        let provider = self.escrow.contract.provider().clone();
        let verifier = SettlementVerifier::new(self.escrow.origin.verifier, provider);
        let rpc = |e: alloy::contract::Error| ChainError::Rpc(e.to_string());
        Ok(Committee {
            signers: verifier.signers().call().await.map_err(rpc)?,
            threshold: usize::from(verifier.threshold().call().await.map_err(rpc)?),
        })
    }

    async fn collect(
        &self,
        intent_id: B256,
        intent: &Intent,
        solver: Address,
        committee: &Committee,
    ) -> Option<Quorum> {
        let request = AttestRequest {
            intent_id,
            solver,
            destination_domain: intent.order.destinationDomain,
        };
        let mut replies = Vec::new();
        for url in &self.attesters {
            replies.push(self.ask(url, request));
        }
        let attestations = futures::future::join_all(replies).await;
        find_quorum(
            attestations.into_iter().flatten(),
            &self.escrow.origin,
            committee,
            &request,
        )
    }

    async fn ask(&self, url: &str, request: AttestRequest) -> Option<Attestation> {
        let reply = self
            .http
            .post(format!("{url}/v1/attest"))
            .timeout(ATTESTER_TIMEOUT)
            .json(&request)
            .send()
            .await;
        match reply {
            Ok(r) if r.status().is_success() => r.json().await.ok(),
            Ok(_) => None,
            Err(error) => {
                tracing::debug!(url, error = %error.without_url(), "attester unreachable");
                None
            }
        }
    }
}

/// Reply of `GET /v1/intents`. Amounts are decimal strings, because JSON numbers lose precision in
/// a browser.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct IntentList {
    /// Tells a client whether this is a local chain or a testnet.
    chain_id: u64,
    escrow: Address,
    intents: Vec<IntentRow>,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct IntentRow {
    intent_id: B256,
    status: String,
    slashed: bool,
    user: Address,
    input_token: Address,
    input_amount: String,
    destination_domain: u64,
    output_token: B256,
    min_output_amount: String,
    output_amount: Option<String>,
    recipient: B256,
    fill_deadline: u64,
    solver: Option<Address>,
    destination_tx_ref: Option<B256>,
    open_tx: Option<B256>,
    last_tx: Option<B256>,
}

impl IntentRow {
    fn new(intent_id: B256, intent: &Intent) -> Self {
        let order = &intent.order;
        Self {
            intent_id,
            status: format!("{:?}", intent.status),
            slashed: intent.slashed,
            user: order.user,
            input_token: order.inputToken,
            input_amount: order.inputAmount.to_string(),
            destination_domain: order.destinationDomain,
            output_token: order.outputToken,
            min_output_amount: order.minOutputAmount.to_string(),
            output_amount: intent.output_amount.map(|a| a.to_string()),
            recipient: order.recipient,
            fill_deadline: order.fillDeadline,
            solver: intent.solver,
            destination_tx_ref: intent.destination_tx_ref,
            open_tx: intent.open_tx,
            last_tx: intent.last_tx,
        }
    }
}

/// Read-only API for the explorer.
pub fn router(origin: Origin, book: SharedBook) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/intents", get(intents))
        .with_state((origin, book))
}

async fn intents(State((origin, book)): State<(Origin, SharedBook)>) -> Json<IntentList> {
    let book = book.read().await;
    Json(IntentList {
        chain_id: origin.chain_id,
        escrow: origin.escrow,
        intents: book
            .intents
            .iter()
            .map(|(id, intent)| IntentRow::new(*id, intent))
            .collect(),
    })
}
