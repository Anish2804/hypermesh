//! How events look in the sinks: a kind, the intent and account they are about, and JSON.

use alloy::primitives::{U256, hex};
use serde_json::{Value, json};

use crate::proto::{Event, event::Body};

/// The columns shared by every event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventView {
    /// Name of the event.
    pub kind: &'static str,
    /// Intent it belongs to.
    pub intent_id: Option<Vec<u8>>,
    /// Solver or user.
    pub account: Option<Vec<u8>>,
    /// All other fields. Hex with a `0x` prefix, amounts as decimal strings.
    pub data: Value,
}

fn hex0x(bytes: &[u8]) -> String {
    hex::encode_prefixed(bytes)
}

/// Intent an event belongs to.
pub fn intent_id(body: &Body) -> Option<&Vec<u8>> {
    match body {
        Body::IntentOpened(e) => Some(&e.intent_id),
        Body::IntentClaimed(e) => Some(&e.intent_id),
        Body::IntentSettled(e) => Some(&e.intent_id),
        Body::IntentRefunded(e) => Some(&e.intent_id),
        Body::IntentCancelled(e) => Some(&e.intent_id),
        Body::InvalidFillReported(e) => Some(&e.intent_id),
        Body::IntentFilled(e) => Some(&e.intent_id),
        Body::EvmLog(_) => None,
    }
}

/// View of a validated event.
pub fn view(event: &Event) -> Option<EventView> {
    let body = event.body.as_ref()?;
    let (kind, account, data) = match body {
        Body::IntentOpened(e) => (
            "IntentOpened",
            Some(&e.user),
            json!({
                "inputToken": hex0x(&e.input_token),
                "inputAmount": U256::from_be_slice(&e.input_amount).to_string(),
                "destinationDomain": e.destination_domain,
                "outputToken": hex0x(&e.output_token),
                "minOutputAmount": e.min_output_amount.to_string(),
                "recipient": hex0x(&e.recipient),
                "exclusiveSolver": hex0x(&e.exclusive_solver),
                "openDeadline": e.open_deadline,
                "fillDeadline": e.fill_deadline,
            }),
        ),
        Body::IntentClaimed(e) => ("IntentClaimed", Some(&e.solver), json!({})),
        Body::IntentSettled(e) => (
            "IntentSettled",
            Some(&e.solver),
            json!({
                "destinationTxRef": hex0x(&e.destination_tx_ref),
                "outputAmount": e.output_amount.to_string(),
            }),
        ),
        Body::IntentRefunded(e) => (
            "IntentRefunded",
            Some(&e.user),
            json!({"solverSlashed": e.solver_slashed}),
        ),
        Body::IntentCancelled(e) => ("IntentCancelled", Some(&e.user), json!({})),
        Body::InvalidFillReported(e) => (
            "InvalidFillReported",
            Some(&e.solver),
            json!({"destinationTxRef": hex0x(&e.destination_tx_ref)}),
        ),
        Body::IntentFilled(e) => (
            "IntentFilled",
            Some(&e.solver),
            json!({
                "outputToken": hex0x(&e.output_token),
                "outputAmount": e.output_amount.to_string(),
                "recipient": hex0x(&e.recipient),
                "fillTimestamp": e.fill_timestamp,
                "destinationTxRef": hex0x(&e.destination_tx_ref),
            }),
        ),
        Body::EvmLog(e) => (
            "EvmLog",
            None,
            json!({
                "topics": e.topics.iter().map(|t| hex0x(t)).collect::<Vec<_>>(),
                "data": hex0x(&e.data),
            }),
        ),
    };
    Some(EventView {
        kind,
        intent_id: intent_id(body).cloned(),
        account: account.cloned(),
        data,
    })
}
