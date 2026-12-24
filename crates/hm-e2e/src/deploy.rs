//! Deploys HyperMesh on local chains and testnets.

use std::path::Path;

use alloy::network::TransactionBuilder as _;
use alloy::primitives::{Address, Bytes, U256, address, keccak256};
use alloy::providers::{DynProvider, Provider};
use alloy::rpc::types::TransactionRequest;
use alloy::signers::local::PrivateKeySigner;
use alloy::sol_types::SolValue;
use hm_chains::evm::{Escrow, connect, send};
use hm_chains::solana::{SolanaReader, create_test_mint};
use hm_chains::sui::{self, SuiReader};
use hm_types::{Erc20, SolverRegistry};
use solana_keypair::Keypair;
use solana_signer::Signer;
use sui_crypto::ed25519::Ed25519PrivateKey;
use sui_rpc::faucet::FaucetClient;
use sui_sdk_types::{Address as SuiAddress, Identifier};
use sui_transaction_builder::{Function, TransactionBuilder};

use crate::{Error, Res};

/// Public Anvil keys, indexes 0 to 8.
const ANVIL_KEYS: [&str; 9] = [
    "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
    "0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d",
    "0x5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a",
    "0x7c852118294e51e653712a81e05800f419141751be58f605c371e15141b007a6",
    "0x47e179ec197488593b187f80a00eb0da91f1b9d0b13f8733639f19c30a34926a",
    "0x8b3a350cf5c34c9194ca85829a2df0ec3153be0318b5e2d3348e872092edffba",
    "0x92db14e403b83dfe3df233f83dfa3a0d7096f21ca9b0d6d6b8d88b2b4ec1564e",
    "0x4bbbf85ce3377467afe5d46f804f221813b2bb87f24d81f60f1fcdbf7cbf4356",
    "0xdbda1821b80551c9d65939329250298aa3472ba22feea921c0cf5d620ea67b97",
];
/// Canonical Permit2 address. The escrow only stores it; these runs use the allowance path.
const PERMIT2: Address = address!("0x000000000022D473030F116dDEE9F6B43aC78BA3");

/// Attestations needed out of [`COMMITTEE`].
pub const THRESHOLD: u8 = 2;
/// Committee size.
pub const COMMITTEE: usize = 3;
/// Shortest grace period the escrow accepts, in seconds.
pub const GRACE: u64 = 600;
/// Bond locked per claimed intent.
pub const BOND: u128 = 100_000_000;

/// Signer for Anvil account `index`.
pub fn anvil_key(index: usize) -> Res<PrivateKeySigner> {
    Ok(ANVIL_KEYS[index].parse()?)
}

/// The origin deployment.
#[derive(Debug, Clone)]
pub struct Origin {
    /// RPC URL.
    pub url: String,
    /// Escrow handle that signs as the deployer.
    pub escrow: Escrow,
    /// Input token.
    pub token: Address,
    /// Stake token.
    pub stake: Address,
    /// Solver registry.
    pub registry: Address,
}

async fn create(provider: &DynProvider, out: &Path, name: &str, args: Vec<u8>) -> Res<Address> {
    let path = out.join(format!("{name}.sol/{name}.json"));
    let text = std::fs::read_to_string(&path)
        .map_err(|e| Error::from(format!("{}: {e}. Run `forge build`.", path.display())))?;
    let artifact: serde_json::Value = serde_json::from_str(&text)?;
    let code: Bytes = artifact["bytecode"]["object"]
        .as_str()
        .ok_or("artifact without bytecode")?
        .parse()?;
    let init = [code.as_ref(), args.as_slice()].concat();
    let tx = TransactionRequest::default().with_deploy_code(init);
    let receipt = provider.send_transaction(tx).await?.get_receipt().await?;
    receipt
        .contract_address
        .filter(|_| receipt.status())
        .ok_or_else(|| format!("{name} was not deployed").into())
}

/// Deploys and configures the EVM contracts.
pub async fn origin(
    url: &str,
    deployer: PrivateKeySigner,
    out: &Path,
    committee: &[Address],
    domains: &[u64],
) -> Res<Origin> {
    let owner = deployer.address();
    let provider = connect(url, deployer).await?;
    let coin = |name: &str| (name.to_owned(), name.to_owned(), U256::from(6)).abi_encode_params();
    let token = create(&provider, out, "MockERC20", coin("TUSD")).await?;
    let stake = create(&provider, out, "MockERC20", coin("STAKE")).await?;

    let mut signers = committee.to_vec();
    signers.sort();
    let args = (owner, signers, U256::from(THRESHOLD), 86_400u64).abi_encode_params();
    let verifier = create(&provider, out, "SettlementVerifier", args).await?;
    let args = (owner, stake, BOND * 10, BOND, 86_400u64).abi_encode_params();
    let registry = create(&provider, out, "SolverRegistry", args).await?;
    let args = (owner, verifier, registry, PERMIT2, GRACE).abi_encode_params();
    let address = create(&provider, out, "IntentEscrow", args).await?;

    send(SolverRegistry::new(registry, &provider).bindEscrow(address)).await?;
    let escrow = Escrow::load(provider, address).await?;
    send(escrow.contract.setInputToken(token, true)).await?;
    for domain in domains {
        send(escrow.contract.setDestinationDomain(*domain, true)).await?;
    }
    Ok(Origin {
        url: url.to_owned(),
        escrow,
        token,
        stake,
        registry,
    })
}

impl Origin {
    /// The same escrow, signing with `key`.
    pub async fn as_signer(&self, key: PrivateKeySigner) -> Res<Escrow> {
        let provider = connect(&self.url, key).await?;
        Ok(Escrow::load(provider, self.escrow.origin.escrow).await?)
    }

    /// Mints input tokens to the user and approves the escrow.
    pub async fn fund_user(&self, user: &Escrow, address: Address, amount: U256) -> Res<()> {
        let token = Erc20::new(self.token, user.contract.provider().clone());
        send(token.mint(address, amount)).await?;
        send(token.approve(self.escrow.origin.escrow, amount)).await?;
        Ok(())
    }

    /// Stakes enough for `bonds` open claims.
    pub async fn register_solver(&self, key: PrivateKeySigner, bonds: u128) -> Res<()> {
        let (address, provider) = (key.address(), connect(&self.url, key).await?);
        // The minimum is ten bonds, and slashing must not push the stake below it.
        let amount = BOND * (bonds + 10);
        let stake = Erc20::new(self.stake, &provider);
        send(stake.mint(address, U256::from(amount))).await?;
        send(stake.approve(self.registry, U256::from(amount))).await?;
        send(SolverRegistry::new(self.registry, &provider).register(amount)).await?;
        Ok(())
    }

    /// Token balance.
    pub async fn balance(&self, token: Address, account: Address) -> Res<U256> {
        let token = Erc20::new(token, self.escrow.contract.provider().clone());
        Ok(token.balanceOf(account).call().await?)
    }
}

/// Mints the output token to a new account funded by the local faucet.
pub async fn solana(reader: &SolanaReader) -> Res<(Keypair, solana_pubkey::Pubkey)> {
    let keypair = Keypair::new();
    reader
        .rpc
        .airdrop(&keypair.pubkey(), 100_000_000_000)
        .await?;
    let mint = solana_mint(reader, &keypair).await?;
    Ok((keypair, mint))
}

/// Creates a test token held by `keypair`.
pub async fn solana_mint(reader: &SolanaReader, keypair: &Keypair) -> Res<solana_pubkey::Pubkey> {
    let program = reader.rpc.account(&reader.program, "confirmed").await?;
    if program.is_none() {
        return Err("the fill program is not deployed".into());
    }
    Ok(create_test_mint(&reader.rpc, keypair, u64::MAX / 2).await?)
}

/// A new key with faucet coins.
pub async fn sui_account(faucet: &str) -> Res<Ed25519PrivateKey> {
    let seed = keccak256(PrivateKeySigner::random().to_bytes());
    let key = Ed25519PrivateKey::new(seed.0);
    let client = FaucetClient::new(faucet).map_err(|e| e.to_string())?;
    let reply = client.request(key.public_key().derive_address()).await;
    reply.map_err(|e| Error::from(format!("faucet: {e}")))?;
    Ok(key)
}

/// Publishes the Move package as immutable (ADR-0023) and returns a reader for it.
pub async fn sui(url: &str, modules: &Path, key: &Ed25519PrivateKey) -> Res<SuiReader> {
    let mut bytecode = Vec::new();
    for entry in std::fs::read_dir(modules)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "mv") {
            bytecode.push(std::fs::read(path)?);
        }
    }
    let framework = [1, 2].map(|n| {
        let mut bytes = [0; 32];
        bytes[31] = n;
        SuiAddress::new(bytes)
    });
    let mut tx = TransactionBuilder::new();
    let upgrade_cap = tx.publish(bytecode, framework.to_vec());
    let make_immutable = Function::new(
        framework[1],
        Identifier::from_static("package"),
        Identifier::from_static("make_immutable"),
    );
    tx.move_call(make_immutable, vec![upgrade_cap]);
    let executed = sui::execute(&mut sui::connect(url)?, tx, key).await?;

    let find = |suffix: &str| -> Res<SuiAddress> {
        executed
            .effects()
            .changed_objects()
            .iter()
            .find(|o| o.object_type().ends_with(suffix))
            .and_then(|o| o.object_id().parse().ok())
            .ok_or_else(|| format!("no {suffix} in the publish effects").into())
    };
    let (package, filler) = (find("package")?, find("::intent_filler::Filler")?);
    Ok(SuiReader::new(url, package, filler)?)
}
