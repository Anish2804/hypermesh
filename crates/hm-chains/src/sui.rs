//! Sui side: reads frozen `FillRecord` objects and calls `intent_filler::fill`.

use std::time::Duration;

use alloy::primitives::{Address, B256, keccak256};
use alloy::signers::local::PrivateKeySigner;
use hm_types::ObservedFill;
use serde::{Deserialize, Serialize};
use sui_crypto::{SuiSigner, ed25519::Ed25519PrivateKey};
use sui_rpc::Client;
use sui_rpc::field::{FieldMask, FieldMaskUtil};
use sui_rpc::proto::sui::rpc::v2::{
    ExecuteTransactionRequest, ExecutedTransaction, GetObjectRequest, GetTransactionRequest, Object,
};
use sui_sdk_types::{Address as SuiAddress, Digest, Identifier, StructTag, TypeTag};
use sui_transaction_builder::{Function, ObjectInput, TransactionBuilder, intent::Coin};
use tokio::sync::Mutex;

use crate::{ChainError, FillRequest, Result, authorize};

const CLOCK: SuiAddress = SuiAddress::from_static("0x6");
const EXECUTION_TIMEOUT: Duration = Duration::from_secs(60);

/// BCS layout of `intent_filler::FillRecord`.
#[derive(Debug, Serialize, Deserialize)]
struct FillRecord {
    id: SuiAddress,
    intent_id: Vec<u8>,
    solver: Vec<u8>,
    output_token: Vec<u8>,
    output_amount: u64,
    recipient: SuiAddress,
    fill_timestamp: u64,
}

/// BCS layout of `intent_filler::FillKey`.
#[derive(Serialize)]
struct FillKey<'a> {
    intent_id: &'a [u8],
    solver: &'a [u8],
}

/// 32-byte id of a coin type, as computed by `intent_escrow::token_id`.
pub fn token_id(coin: &StructTag) -> B256 {
    // Move prints addresses as 64 hex digits without a prefix.
    let address: String = coin
        .address()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    keccak256(format!("{address}::{}::{}", coin.module(), coin.name()))
}

/// Reads fills.
#[derive(Clone)]
pub struct SuiReader {
    client: Client,
    /// Package that defines `intent_filler`.
    pub package: SuiAddress,
    /// The shared `Filler` object.
    pub filler: SuiAddress,
}

impl std::fmt::Debug for SuiReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SuiReader")
            .field("package", &self.package)
            .field("filler", &self.filler)
            .finish_non_exhaustive()
    }
}

/// `None` for "not found", an error for everything else.
fn optional<T>(reply: std::result::Result<T, tonic::Status>) -> Result<Option<T>> {
    match reply {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.code() == tonic::Code::NotFound => Ok(None),
        Err(e) => Err(ChainError::Rpc(e.message().to_owned())),
    }
}

impl SuiReader {
    /// Reader for the gRPC node at `url`. Each attester should use its own.
    pub fn new(url: &str, package: SuiAddress, filler: SuiAddress) -> Result<Self> {
        Ok(Self {
            client: connect(url)?,
            package,
            filler,
        })
    }

    /// A connection that shares this reader's channel.
    pub fn client(&self) -> Client {
        self.client.clone()
    }

    fn type_of(&self, name: &'static str) -> StructTag {
        StructTag::new(
            self.package,
            Identifier::from_static("intent_filler"),
            Identifier::from_static(name),
            vec![],
        )
    }

    /// Address of the record of `solver`'s fill of `intent_id`.
    pub fn record_address(&self, intent_id: B256, solver: Address) -> Result<SuiAddress> {
        let key = FillKey {
            intent_id: intent_id.as_slice(),
            solver: solver.as_slice(),
        };
        let key = bcs::to_bytes(&key).map_err(|e| ChainError::Data(e.to_string()))?;
        let key_type = TypeTag::from(self.type_of("FillKey"));
        Ok(self.filler.derive_object_id(&key_type, &key))
    }

    async fn object(&self, address: &SuiAddress, fields: &[&str]) -> Result<Option<Object>> {
        let request = GetObjectRequest::new(address)
            .with_read_mask(FieldMask::from_paths(fields.iter().copied()));
        let reply = self
            .client
            .clone()
            .ledger_client()
            .get_object(request)
            .await;
        Ok(optional(reply)?.and_then(|r| r.into_inner().object))
    }

    /// The fill, once the transaction that made it is in a certified checkpoint.
    pub async fn observe(&self, intent_id: B256, solver: Address) -> Result<Option<ObservedFill>> {
        let address = self.record_address(intent_id, solver)?;
        let fields = ["object_type", "contents", "previous_transaction"];
        let Some(object) = self.object(&address, &fields).await? else {
            return Ok(None);
        };
        let malformed = |what: &str| ChainError::Data(format!("fill record {address}: {what}"));
        let object_type: StructTag = object
            .object_type()
            .parse()
            .map_err(|_| malformed("type"))?;
        if object_type != self.type_of("FillRecord") {
            return Err(malformed("wrong type"));
        }
        let record: FillRecord =
            bcs::from_bytes(object.contents().value()).map_err(|_| malformed("contents"))?;
        // The record is frozen, so its last transaction is the fill itself.
        let digest: Digest = object
            .previous_transaction()
            .parse()
            .map_err(|_| malformed("digest"))?;

        let request = GetTransactionRequest::default()
            .with_digest(digest.to_string())
            .with_read_mask(FieldMask::from_paths(["checkpoint"]));
        let reply = self
            .client
            .clone()
            .ledger_client()
            .get_transaction(request)
            .await;
        let checkpoint = optional(reply)?
            .and_then(|r| r.into_inner().transaction)
            .and_then(|t| t.checkpoint);
        if checkpoint.is_none() {
            return Ok(None);
        }

        let fill = ObservedFill {
            intent_id: B256::try_from(&record.intent_id[..]).map_err(|_| malformed("id"))?,
            tx_ref: B256::from(digest.into_inner()),
            output_token: B256::try_from(&record.output_token[..])
                .map_err(|_| malformed("token"))?,
            output_amount: record.output_amount,
            recipient: B256::from(record.recipient.into_inner()),
            solver: Address::try_from(&record.solver[..]).map_err(|_| malformed("solver"))?,
            timestamp: record.fill_timestamp,
        };
        if (fill.intent_id, fill.solver) != (intent_id, solver) {
            return Err(malformed("another key"));
        }
        Ok(Some(fill))
    }
}

/// gRPC client for `url`.
pub fn connect(url: &str) -> Result<Client> {
    Client::new(url).map_err(|e| ChainError::Config(e.to_string()))
}

/// Signs, executes and waits for the checkpoint. Fails if execution aborts.
pub async fn execute(
    client: &mut Client,
    mut builder: TransactionBuilder,
    key: &Ed25519PrivateKey,
) -> Result<ExecutedTransaction> {
    builder.set_sender(key.public_key().derive_address());
    // Building simulates the transaction, so a Move abort already shows up here.
    let tx = builder
        .build(client)
        .await
        .map_err(|e| ChainError::Rejected(e.to_string()))?;
    let signature = key
        .sign_transaction(&tx)
        .map_err(|e| ChainError::Config(e.to_string()))?;
    let request = ExecuteTransactionRequest::new(tx.into())
        .with_signatures(vec![signature.into()])
        .with_read_mask(FieldMask::from_paths(["effects"]));
    let reply = client
        .execute_transaction_and_wait_for_checkpoint(request, EXECUTION_TIMEOUT)
        .await
        .map_err(|e| ChainError::Rpc(e.to_string()))?;
    let executed = reply
        .into_inner()
        .transaction
        .ok_or_else(|| ChainError::Data("no transaction in the reply".into()))?;
    if !executed.effects().status().success() {
        return Err(ChainError::Rejected(format!(
            "{:?}",
            executed.effects().status().error_opt()
        )));
    }
    Ok(executed)
}

/// Fills from one account.
pub struct SuiFiller {
    /// Where to read and send.
    pub reader: SuiReader,
    key: Ed25519PrivateKey,
    coins: Vec<StructTag>,
    /// Two transactions in flight could pick the same gas coin and lock it for the epoch.
    in_flight: Mutex<()>,
}

impl std::fmt::Debug for SuiFiller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SuiFiller")
            .field("reader", &self.reader)
            .field("coins", &self.coins)
            .finish_non_exhaustive()
    }
}

impl SuiFiller {
    /// Fills with any of `coins`, owned by `key`.
    pub fn new(reader: SuiReader, key: Ed25519PrivateKey, coins: Vec<StructTag>) -> Self {
        Self {
            reader,
            key,
            coins,
            in_flight: Mutex::new(()),
        }
    }

    pub(crate) fn coin(&self, token: B256) -> Option<&StructTag> {
        self.coins.iter().find(|coin| token_id(coin) == token)
    }

    /// See [`crate::Filler::already_filled`].
    pub async fn already_filled(&self, intent_id: B256, solver: Address) -> Result<bool> {
        let address = self.reader.record_address(intent_id, solver)?;
        let record = self.reader.object(&address, &["object_id"]).await?;
        Ok(record.is_some())
    }

    /// See [`crate::Filler::fill`].
    pub async fn fill(&self, request: &FillRequest, solver: &PrivateKeySigner) -> Result<()> {
        let coin = self
            .coin(request.output_token)
            .ok_or_else(|| ChainError::Config("coin not configured".into()))?;
        let sender = self.key.public_key().derive_address();
        let signature = authorize(
            solver,
            B256::from(self.reader.filler.into_inner()),
            request.intent_id,
            B256::from(sender.into_inner()),
        )?;

        let mut tx = TransactionBuilder::new();
        let payment = tx.intent(Coin::new(coin.clone(), request.amount));
        let arguments = vec![
            tx.object(
                ObjectInput::new(self.reader.filler)
                    .as_shared()
                    .with_mutable(true),
            ),
            tx.pure(&request.intent_id.to_vec()),
            tx.pure(&SuiAddress::new(request.recipient.0)),
            payment,
            tx.pure(&solver.address().to_vec()),
            tx.pure(&signature.to_vec()),
            tx.object(ObjectInput::new(CLOCK).as_shared().with_mutable(false)),
        ];
        let function = Function::new(
            self.reader.package,
            Identifier::from_static("intent_filler"),
            Identifier::from_static("fill"),
        )
        .with_type_args(vec![TypeTag::from(coin.clone())]);
        tx.move_call(function, arguments);

        let _guard = self.in_flight.lock().await;
        execute(&mut self.reader.client.clone(), tx, &self.key).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_id_hashes_the_move_type_string() {
        // `cast keccak "0000…0002::sui::SUI"` (64 hex digits).
        assert_eq!(token_id(&StructTag::sui()).to_string(), SUI_ID);
    }

    const SUI_ID: &str = "0x6696387aecbb705205026783042f803871c190570dd0a57882d9d35ee0df700c";
}
