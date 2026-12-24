//! `hm`: open an intent and see what became of it. The user's key is read from `HM_USER_KEY`.

use alloy::primitives::{Address, B256, Bytes, U256};
use alloy::signers::local::PrivateKeySigner;
use clap::{Args, Parser, Subcommand};
use hm_chains::cli::key_from_env;
use hm_chains::evm::{Escrow, IntentBook, connect, send};
use hm_chains::sui::token_id;
use hm_types::{Erc20, Order};
use solana_pubkey::Pubkey;
use sui_sdk_types::StructTag;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, Parser)]
#[command(name = "hm", about)]
struct Cli {
    /// Origin RPC URL.
    #[arg(
        long,
        env = "HM_ORIGIN_RPC",
        default_value = "http://127.0.0.1:18545",
        hide_env_values = true
    )]
    origin_rpc: String,
    /// `IntentEscrow` address.
    #[arg(long, env = "HM_ESCROW")]
    escrow: Address,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Lock input tokens and ask for output tokens on another chain. Approves the escrow first.
    Open(Open),
    /// Show one intent.
    Status {
        /// Id printed by `open`.
        intent_id: B256,
        /// Block the escrow was deployed in.
        #[arg(long, env = "HM_DEPLOY_BLOCK", default_value_t = 0)]
        deploy_block: u64,
    },
    /// Take the input back while no solver has claimed the intent.
    Cancel {
        /// Id printed by `open`.
        intent_id: B256,
        /// Block the escrow was deployed in.
        #[arg(long, env = "HM_DEPLOY_BLOCK", default_value_t = 0)]
        deploy_block: u64,
    },
}

#[derive(Debug, Args)]
struct Open {
    /// Input token.
    #[arg(long)]
    input_token: Address,
    /// Input amount in base units.
    #[arg(long)]
    input_amount: U256,
    /// Destination domain id (docs/specs/domains.md).
    #[arg(long)]
    domain: u64,
    /// Solana mint, Sui coin type such as `0x2::sui::SUI`, or 32 bytes in hex.
    #[arg(long, value_parser = output_token)]
    output_token: B256,
    /// Least acceptable output in base units.
    #[arg(long)]
    min_output: u64,
    /// Solana owner address, Sui address, or 32 bytes in hex.
    #[arg(long, value_parser = account)]
    recipient: B256,
    /// Only this solver may fill the intent.
    #[arg(long, default_value_t = Address::ZERO)]
    solver: Address,
    /// Seconds a solver has to fill the intent.
    #[arg(long, default_value_t = 1800)]
    window: u64,
}

fn account(value: &str) -> Result<B256, String> {
    let parsed = if value.starts_with("0x") {
        value.parse().ok()
    } else {
        value
            .parse()
            .ok()
            .map(|key: Pubkey| B256::from(key.to_bytes()))
    };
    parsed
        .filter(|id| !id.is_zero())
        .ok_or_else(|| "neither a base58 address nor 0x and 64 hex digits".to_owned())
}

fn output_token(value: &str) -> Result<B256, String> {
    match value.parse::<StructTag>() {
        Ok(coin) => Ok(token_id(&coin)),
        Err(_) => account(value),
    }
}

async fn open(escrow: &Escrow, key: &PrivateKeySigner, args: Open) -> Res<()> {
    let user = key.address();
    let deadline = escrow.head().await?.1 + args.window;
    let order = Order {
        user,
        inputToken: args.input_token,
        inputAmount: args.input_amount,
        destinationDomain: args.domain,
        outputToken: args.output_token,
        minOutputAmount: args.min_output,
        recipient: args.recipient,
        exclusiveSolver: args.solver,
        // Nonces only have to be unique per user.
        nonce: B256::from(PrivateKeySigner::random().to_bytes()).into(),
        openDeadline: deadline,
        fillDeadline: deadline,
    };
    let token = Erc20::new(args.input_token, escrow.contract.provider().clone());
    send(token.approve(escrow.origin.escrow, args.input_amount)).await?;
    let tx = send(escrow.contract.open(order.clone(), Bytes::new())).await?;
    println!("intent {}", escrow.origin.intent_id(&order));
    println!("transaction {tx}");
    Ok(())
}

#[tokio::main]
async fn main() -> Res<()> {
    let cli = Cli::parse();
    // Reading needs no key, but the client always has a signer: use one without funds.
    let key = match &cli.command {
        Command::Status { .. } => PrivateKeySigner::random(),
        _ => key_from_env("HM_USER_KEY")?,
    };
    let escrow = Escrow::load(connect(&cli.origin_rpc, key.clone()).await?, cli.escrow).await?;
    let find = async |id: B256, deploy_block: u64| -> Res<_> {
        let mut book = IntentBook::new(deploy_block, 0);
        book.sync(&escrow).await?;
        Ok(book.intents.remove(&id).ok_or("unknown intent")?)
    };
    match cli.command {
        Command::Open(args) => open(&escrow, &key, args).await?,
        Command::Status {
            intent_id,
            deploy_block,
        } => {
            let intent = find(intent_id, deploy_block).await?;
            println!("status {:?}", intent.status);
            println!("slashed {}", intent.slashed);
            if let Some(solver) = intent.solver {
                println!("solver {solver}");
            }
            if let Some(amount) = intent.output_amount {
                println!("delivered {amount}");
            }
            if let Some(reference) = intent.destination_tx_ref {
                println!("fill reference {reference}");
            }
        }
        Command::Cancel {
            intent_id,
            deploy_block,
        } => {
            let intent = find(intent_id, deploy_block).await?;
            println!(
                "transaction {}",
                send(escrow.contract.cancel(intent.order)).await?
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use alloy::primitives::b256;

    use super::*;

    #[test]
    fn parses_addresses_and_tokens_of_both_chains() {
        let wrapped_sol = "So11111111111111111111111111111111111111112";
        // Base58 decoded independently.
        let expected = b256!("0x069b8857feab8184fb687f634618c035dac439dc1aeb3b5598a0f00000000001");
        assert_eq!(account(wrapped_sol), Ok(expected));
        assert_eq!(output_token(wrapped_sol), Ok(expected));
        assert_eq!(
            output_token("0x2::sui::SUI"),
            Ok(token_id(&StructTag::sui()))
        );
        let hex = B256::repeat_byte(7).to_string();
        assert_eq!(account(&hex), Ok(B256::repeat_byte(7)));
        assert!(account(&B256::ZERO.to_string()).is_err());
        assert!(account("0x1234").is_err());
        assert!(account("alice").is_err());
    }
}
