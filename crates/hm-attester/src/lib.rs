//! `hm-attester`: one member of the settlement committee.
//!
//! A request names only an intent, a solver and a destination. Everything that gets signed is read
//! by the attester itself from its own node, so neither the relayer nor the solver can influence
//! it. Bad fills are signed too: the escrow decides whether a fill satisfies the order
//! (docs/specs/fills.md).

use std::collections::BTreeMap;
use std::sync::Arc;

use alloy::primitives::{Address, B256};
use alloy::signers::{SignerSync, local::PrivateKeySigner};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use hm_chains::{ChainError, Destination, Result};
use hm_types::{Attestation, Origin};
use serde::{Deserialize, Serialize};

/// Which fill to attest.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttestRequest {
    /// Intent id on the origin chain.
    pub intent_id: B256,
    /// Origin address of the solver.
    pub solver: Address,
    /// Domain the fill is expected on.
    pub destination_domain: u64,
}

/// Signing key plus read access to the destination chains.
#[derive(Debug)]
pub struct Attester {
    key: PrivateKeySigner,
    origin: Origin,
    destinations: BTreeMap<u64, Destination>,
}

impl Attester {
    /// Attester for intents of `origin` only.
    pub fn new(
        key: PrivateKeySigner,
        origin: Origin,
        destinations: BTreeMap<u64, Destination>,
    ) -> Self {
        Self {
            key,
            origin,
            destinations,
        }
    }

    /// Signs the final fill, or returns `None` while there is none.
    pub async fn attest(&self, request: AttestRequest) -> Result<Option<Attestation>> {
        let domain = request.destination_domain;
        let destination = self
            .destinations
            .get(&domain)
            .ok_or_else(|| ChainError::Config(format!("unknown domain {domain}")))?;
        let Some(observed) = destination
            .observe(request.intent_id, request.solver)
            .await?
        else {
            return Ok(None);
        };
        let fill = observed.into_fill(self.origin.escrow, domain);
        let signature = self
            .key
            .sign_hash_sync(&self.origin.fill_digest(&fill))
            .map_err(|e| ChainError::Config(e.to_string()))?;
        tracing::info!(intent = %request.intent_id, amount = fill.outputAmount, "attested");
        Ok(Some(Attestation {
            fill,
            signer: self.key.address(),
            signature,
        }))
    }
}

/// HTTP API: `POST /v1/attest` returns 200 with an attestation, or 404 while no final fill exists.
pub fn router(attester: Arc<Attester>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/attest", post(attest))
        .with_state(attester)
}

async fn attest(
    State(attester): State<Arc<Attester>>,
    Json(request): Json<AttestRequest>,
) -> Response {
    match attester.attest(request).await {
        Ok(Some(attestation)) => Json(attestation).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "no final fill").into_response(),
        Err(ChainError::Config(message)) => (StatusCode::BAD_REQUEST, message).into_response(),
        Err(error) => {
            tracing::warn!(%error, intent = %request.intent_id, "cannot observe");
            (StatusCode::BAD_GATEWAY, "destination unavailable").into_response()
        }
    }
}
