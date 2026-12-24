//! Attesters that fail or lie, and services that get killed.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use alloy::signers::{SignerSync, local::PrivateKeySigner};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use hm_attester::{AttestRequest, Attester, router};
use hm_types::Origin;
use tokio::task::JoinHandle;

use hm_e2e::Res;

/// Counts what was injected, so the report can prove that faults happened.
#[derive(Debug, Default)]
pub struct Counters {
    /// Attestation requests answered with an error on purpose.
    pub dropped: AtomicU64,
    /// Attestations with a falsified amount.
    pub lies: AtomicU64,
    /// Services killed and restarted.
    pub kills: AtomicU64,
}

/// xorshift64*: reproducible, and good enough to pick faults.
#[derive(Debug)]
pub struct Rng(AtomicU64);

impl Rng {
    /// Same seed, same sequence.
    pub fn new(seed: u64) -> Self {
        Self(AtomicU64::new(seed | 1))
    }

    /// Next value below `n`.
    pub fn below(&self, n: u64) -> u64 {
        let step = |mut x: u64| {
            x ^= x >> 12;
            x ^= x << 25;
            x ^ (x >> 27)
        };
        let previous = self
            .0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |x| Some(step(x)))
            .unwrap_or_else(|x| x);
        (step(previous).wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) % n
    }
}

#[derive(Clone)]
struct Outage {
    percent: u64,
    rng: Arc<Rng>,
    counters: Arc<Counters>,
}

async fn maybe_fail(State(outage): State<Outage>, request: Request, next: Next) -> Response {
    if outage.rng.below(100) < outage.percent {
        outage.counters.dropped.fetch_add(1, Ordering::Relaxed);
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    next.run(request).await
}

async fn serve(router: Router) -> Res<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(url)
}

/// An honest attester that drops `percent` of its requests.
pub async fn flaky_attester(
    attester: Arc<Attester>,
    percent: u64,
    rng: Arc<Rng>,
    counters: Arc<Counters>,
) -> Res<String> {
    let outage = Outage {
        percent,
        rng,
        counters,
    };
    serve(router(attester).layer(middleware::from_fn_with_state(outage, maybe_fail))).await
}

/// A compromised member: a real key signing a wrong amount for every fill.
pub async fn lying_attester(
    honest: Arc<Attester>,
    key: PrivateKeySigner,
    origin: Origin,
    counters: Arc<Counters>,
) -> Res<String> {
    let lie = move |Json(request): Json<AttestRequest>| async move {
        let Ok(Some(mut attestation)) = honest.attest(request).await else {
            return StatusCode::NOT_FOUND.into_response();
        };
        attestation.fill.outputAmount = attestation.fill.outputAmount.saturating_mul(2);
        match key.sign_hash_sync(&origin.fill_digest(&attestation.fill)) {
            Ok(signature) => attestation.signature = signature,
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
        counters.lies.fetch_add(1, Ordering::Relaxed);
        Json(attestation).into_response()
    };
    serve(Router::new().route("/v1/attest", post(lie))).await
}

/// Runs the service built by `start`, killing and rebuilding it every `lifetime`. A kill drops the
/// task wherever it is, as a crash would.
pub fn crash_loop<S, F>(start: S, lifetime: Duration, counters: Arc<Counters>) -> JoinHandle<()>
where
    S: Fn() -> F + Send + 'static,
    F: Future<Output = Res<()>> + Send + 'static,
{
    tokio::spawn(async move {
        loop {
            match tokio::time::timeout(lifetime, start()).await {
                Err(_) => {
                    counters.kills.fetch_add(1, Ordering::Relaxed);
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error, "service stopped");
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                Ok(Ok(())) => return,
            }
        }
    })
}
