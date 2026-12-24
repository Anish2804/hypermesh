//! Runs a batch of intents through the real programs on local chains, with crashes, outages and a
//! compromised attester, then audits every balance. Exits with an error if anything is off.
//!
//! `scripts/e2e.sh` starts the chains. All amounts and latencies are from local test chains.

mod attacks;
mod deploy;
mod faults;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alloy::primitives::{Address, B256, Bytes, U256, keccak256};
use alloy::providers::ext::AnvilApi;
use alloy::signers::local::PrivateKeySigner;
use attacks::{Attacker, Results, total, valid_fill};
use clap::Parser;
use deploy::{BOND, COMMITTEE, GRACE, Origin, anvil_key};
use faults::{Counters, Rng, crash_loop, flaky_attester, lying_attester};
use hm_attester::Attester;
use hm_chains::cli::DestinationArgs;
use hm_chains::evm::{Escrow, Intent, IntentBook, confirm, submit};
use hm_chains::solana::{SolanaFiller, SolanaReader, associated_token, token_balance};
use hm_chains::sui::{SuiFiller, SuiReader, token_id};
use hm_chains::{Destination, FillRequest, Filler};
use hm_relayer::Relayer;
use hm_solver::{Behaviour, Policy, Quote, Solver};
use hm_types::{Order, Status};
use serde::Serialize;
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use sui_crypto::ed25519::Ed25519PrivateKey;
use sui_rpc::proto::sui::rpc::v2::GetBalanceRequest;
use sui_sdk_types::StructTag;

type Error = Box<dyn std::error::Error + Send + Sync>;
type Res<T> = Result<T, Error>;

/// 1.00 input token; the solver keeps 1%.
const INPUT: u64 = 1_000_000;
const OUTPUT: u64 = 990_000;
const FILL_WINDOW: u64 = 3_600;
/// Fill window of the intents that a solver fills too late.
const LATE_WINDOW: u64 = 30;
const POLL: Duration = Duration::from_millis(400);

#[derive(Debug, Parser)]
#[command(about)]
struct Args {
    /// Anvil RPC. The run moves its clock, so it needs its own instance.
    #[arg(long)]
    evm_rpc: String,
    /// Foundry output directory.
    #[arg(long, default_value = "contracts/evm/out")]
    evm_out: PathBuf,
    /// Compiled Move modules. Enables Sui.
    #[arg(long)]
    sui_modules: Option<PathBuf>,
    /// Sui faucet.
    #[arg(long, default_value = "http://127.0.0.1:19123")]
    sui_faucet: String,
    /// Intents per destination.
    #[arg(long, default_value_t = 100)]
    intents: usize,
    /// Percent of requests each honest attester drops.
    #[arg(long, default_value_t = 20)]
    outage_percent: u64,
    /// Seconds until a relayer or solver is killed.
    #[arg(long, default_value_t = 7)]
    lifetime: u64,
    /// Seconds to wait for all fills to be processed.
    #[arg(long, default_value_t = 240)]
    timeout: u64,
    /// Seed of the injected faults.
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Afterwards, serve the relayer's API on this address until interrupted.
    #[arg(long)]
    serve: Option<std::net::SocketAddr>,
    #[command(flatten)]
    destinations: DestinationArgs,
}

/// How an intent must end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
enum Outcome {
    /// Filled correctly and settled.
    Settled,
    /// The committee attested a bad fill: refund plus bond.
    SlashedForBadFill,
    /// Claimed and never filled: refund plus bond.
    SlashedForTimeout,
    /// Never claimed: refund.
    Refunded,
}

/// Who fills an intent. `None` is nobody: it is unprofitable, or reserved for an absent solver.
const BEHAVIOURS: [Option<Behaviour>; 6] = [
    Some(Behaviour::Honest),
    Some(Behaviour::Underfill),
    Some(Behaviour::WrongRecipient),
    Some(Behaviour::Late),
    Some(Behaviour::Vanish),
    None,
];

/// 70% honest, 6% for each of the five ways to go wrong.
fn plan(index: usize) -> Option<Behaviour> {
    match index % 50 {
        0..35 => BEHAVIOURS[0],
        k => BEHAVIOURS[1 + (k - 35) / 3],
    }
}

fn expected(behaviour: Option<Behaviour>) -> Outcome {
    match behaviour {
        Some(Behaviour::Honest) => Outcome::Settled,
        Some(Behaviour::Vanish) => Outcome::SlashedForTimeout,
        Some(_) => Outcome::SlashedForBadFill,
        None => Outcome::Refunded,
    }
}

fn outcome(intent: &Intent) -> Option<Outcome> {
    match (intent.status, intent.slashed, intent.destination_tx_ref) {
        (Status::Settled, false, Some(_)) => Some(Outcome::Settled),
        (Status::Refunded, true, Some(_)) => Some(Outcome::SlashedForBadFill),
        (Status::Refunded, true, None) => Some(Outcome::SlashedForTimeout),
        (Status::Refunded, false, None) => Some(Outcome::Refunded),
        _ => None,
    }
}

/// Destination accounts. Solvers share the Solana one; on Sui each has its own, because parallel
/// transactions of one account would compete for its gas coin.
struct Chains {
    solana: Option<(u64, SolanaReader, Arc<Keypair>, Pubkey)>,
    sui: Option<(u64, SuiReader)>,
}

impl Chains {
    async fn setup(args: &Args) -> Res<Self> {
        let solana = match args.destinations.solana()? {
            Some(reader) => {
                let (keypair, mint) = deploy::solana(&reader).await?;
                let domain = args.destinations.solana_domain;
                Some((domain, reader, Arc::new(keypair), mint))
            }
            None => None,
        };
        let sui = match &args.sui_modules {
            Some(modules) => {
                let key = deploy::sui_account(&args.sui_faucet).await?;
                let reader = deploy::sui(&args.destinations.sui_rpc, modules, &key).await?;
                Some((args.destinations.sui_domain, reader))
            }
            None => None,
        };
        if solana.is_none() && sui.is_none() {
            return Err("enable a destination: --solana-program or --sui-modules".into());
        }
        Ok(Self { solana, sui })
    }

    /// (domain, output token) of each destination.
    fn tokens(&self) -> Vec<(u64, B256)> {
        let solana = self.solana.iter();
        let sui = self.sui.iter();
        solana
            .map(|(domain, _, _, mint)| (*domain, B256::from(mint.to_bytes())))
            .chain(sui.map(|(domain, _)| (*domain, token_id(&StructTag::sui()))))
            .collect()
    }

    fn readers(&self) -> BTreeMap<u64, Destination> {
        let mut readers = BTreeMap::new();
        if let Some((domain, reader, ..)) = &self.solana {
            readers.insert(*domain, Destination::Solana(reader.clone()));
        }
        if let Some((domain, reader)) = &self.sui {
            readers.insert(*domain, Destination::Sui(reader.clone()));
        }
        readers
    }

    fn fillers(&self, sui_key: Option<&Ed25519PrivateKey>) -> BTreeMap<u64, Filler> {
        let mut fillers = BTreeMap::new();
        if let Some((domain, reader, keypair, mint)) = &self.solana {
            let filler = SolanaFiller {
                reader: reader.clone(),
                keypair: keypair.insecure_clone(),
                mint: B256::from(mint.to_bytes()),
            };
            fillers.insert(*domain, Filler::Solana(filler));
        }
        if let (Some((domain, reader)), Some(key)) = (&self.sui, sui_key) {
            let filler = SuiFiller::new(reader.clone(), key.clone(), vec![StructTag::sui()]);
            fillers.insert(*domain, Filler::Sui(filler));
        }
        fillers
    }

    /// What `recipient` holds on `domain`. Recipients are fresh, so this is what they were paid.
    async fn received(&self, domain: u64, recipient: B256) -> Res<u64> {
        if let Some((_, reader, _, mint)) = self.solana.as_ref().filter(|s| s.0 == domain) {
            let account = associated_token(&Pubkey::new_from_array(recipient.0), mint);
            return Ok(token_balance(&reader.rpc, &account).await?);
        }
        let mut client = self
            .sui
            .as_ref()
            .filter(|s| s.0 == domain)
            .map(|(_, reader)| reader.client())
            .ok_or("unknown domain")?;
        let request = GetBalanceRequest::default()
            .with_owner(sui_sdk_types::Address::new(recipient.0).to_string())
            .with_coin_type(StructTag::sui().to_string());
        let reply = client.state_client().get_balance(request).await?;
        Ok(reply.into_inner().balance().balance())
    }
}

struct SolverAccount {
    behaviour: Behaviour,
    key: PrivateKeySigner,
    sui: Option<Ed25519PrivateKey>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    environment: &'static str,
    intents: usize,
    outcomes: BTreeMap<Outcome, usize>,
    /// Intents that didn't end as planned.
    wrong_outcome: usize,
    /// Recipients that were paid a different amount than planned.
    wrong_payouts: usize,
    /// Origin-side accounting errors.
    accounting_errors: Vec<String>,
    attacks: BTreeMap<&'static str, String>,
    attacks_rejected: usize,
    attacks_total: usize,
    destination_attacks_rejected: usize,
    destination_attacks_total: usize,
    dropped_attestations: u64,
    false_attestations: u64,
    services_killed: u64,
    /// Seconds from opening to settlement by domain, honest intents only: (p50, p95).
    local_latency_seconds: BTreeMap<u64, (u64, u64)>,
    run_seconds: u64,
}

impl Report {
    fn passed(&self) -> bool {
        self.wrong_outcome == 0
            && self.wrong_payouts == 0
            && self.accounting_errors.is_empty()
            && self.attacks_rejected == self.attacks_total
            && self.destination_attacks_rejected == self.destination_attacks_total
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[tokio::main]
async fn main() -> Res<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let args = Args::parse();
    let serve = args.serve;
    let (report, origin, book) = run(args).await?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    if let Some(address) = serve {
        let listener = tokio::net::TcpListener::bind(address).await?;
        tracing::info!(%address, "serving the intents");
        let router = hm_relayer::router(origin, Arc::new(book.into()));
        axum::serve(listener, router).await?;
    }
    if report.passed() {
        Ok(())
    } else {
        Err("the run did not end as planned".into())
    }
}

async fn run(args: Args) -> Res<(Report, hm_types::Origin, IntentBook)> {
    let started = Instant::now();
    let chains = Chains::setup(&args).await?;
    let tokens = chains.tokens();
    let committee: Vec<_> = (0..COMMITTEE).map(|_| PrivateKeySigner::random()).collect();
    let members: Vec<Address> = committee.iter().map(PrivateKeySigner::address).collect();
    let domains: Vec<u64> = tokens.iter().map(|t| t.0).collect();
    let origin = deploy::origin(&args.evm_rpc, &args.evm_out, &members, &domains).await?;
    tracing::info!(escrow = %origin.escrow.origin.escrow, "deployed");

    // Anvil accounts: 1 user, 2 and 3 relayers, 4 to 8 solvers.
    let total_intents = args.intents * tokens.len();
    let mut solvers = Vec::new();
    for (i, behaviour) in BEHAVIOURS.into_iter().flatten().enumerate() {
        let key = anvil_key(4 + i)?;
        origin
            .register_solver(key.clone(), total_intents as u128)
            .await?;
        let sui = match chains.sui {
            Some(_) => Some(deploy::sui_account(&args.sui_faucet).await?),
            None => None,
        };
        solvers.push(SolverAccount {
            behaviour,
            key,
            sui,
        });
    }
    let user_key = anvil_key(1)?;
    let user = origin.as_signer(user_key.clone()).await?;
    let user_funds = U256::from(INPUT) * U256::from(total_intents);
    origin
        .fund_user(&user, user_key.address(), user_funds)
        .await?;

    // Two honest but unreliable attesters and a compromised one: both honest ones are needed.
    let counters = Arc::new(Counters::default());
    let rng = Arc::new(Rng::new(args.seed));
    let attester = |key: &PrivateKeySigner| {
        Arc::new(Attester::new(
            key.clone(),
            origin.escrow.origin,
            chains.readers(),
        ))
    };
    let mut urls = Vec::new();
    for key in &committee[..2] {
        let (rng, counters) = (rng.clone(), counters.clone());
        urls.push(flaky_attester(attester(key), args.outage_percent, rng, counters).await?);
    }
    let liar = committee[2].clone();
    urls.push(
        lying_attester(
            attester(&liar),
            liar,
            origin.escrow.origin,
            counters.clone(),
        )
        .await?,
    );

    // Two competing relayers and five solvers, all crashing regularly.
    let lifetime = Duration::from_secs(args.lifetime);
    let mut services = Vec::new();
    for index in [2, 3] {
        let (origin, urls, key) = (origin.clone(), urls.clone(), anvil_key(index)?);
        let start = move || {
            let (origin, urls, key) = (origin.clone(), urls.clone(), key.clone());
            async move {
                let escrow = origin.as_signer(key).await?;
                let relayer = Relayer::new(escrow, IntentBook::new(0, 0), urls);
                relayer.run(POLL).await;
                Ok(())
            }
        };
        services.push(crash_loop(start, lifetime, counters.clone()));
    }
    let chains = Arc::new(chains);
    for solver in &solvers {
        let policy = Policy {
            quotes: tokens
                .iter()
                .map(|(_, token)| Quote {
                    input_token: origin.token,
                    output_token: *token,
                    numerator: 99,
                    denominator: 100,
                })
                .collect(),
            min_time_to_claim: Duration::from_secs(5),
            min_time_to_fill: Duration::from_secs(5),
            behaviour: solver.behaviour,
        };
        let (origin, chains, key) = (origin.clone(), chains.clone(), solver.key.clone());
        let sui = solver.sui.clone();
        let start = move || {
            let (origin, key, policy) = (origin.clone(), key.clone(), policy.clone());
            let fillers = chains.fillers(sui.as_ref());
            async move {
                let escrow = origin.as_signer(key.clone()).await?;
                let book = IntentBook::new(0, 0);
                Solver::new(escrow, book, key, fillers, policy)
                    .run(POLL)
                    .await;
                Ok(())
            }
        };
        services.push(crash_loop(start, lifetime, counters.clone()));
    }

    // Setup mined a block per transaction. From here the chain keeps real time, like a testnet:
    // instant blocks would move its clock ahead by a second each.
    let provider = origin.escrow.contract.provider();
    provider.anvil_set_time(unix_now()).await?;
    provider.anvil_set_interval_mining(1).await?;
    provider.anvil_mine(Some(1), None).await?;

    // Open everything.
    let nobody = Address::repeat_byte(0x99);
    let mut planned: HashMap<B256, Option<Behaviour>> = HashMap::new();
    let mut nonce = 0u64;
    let mut opening = Vec::new();
    for index in 0..args.intents {
        for (domain, token) in &tokens {
            let behaviour = plan(index);
            let window = match behaviour {
                Some(Behaviour::Late) => LATE_WINDOW,
                _ => FILL_WINDOW,
            };
            let now = origin.escrow.head().await?.1.max(unix_now());
            let solver = solvers.iter().find(|s| Some(s.behaviour) == behaviour);
            let unprofitable = behaviour.is_none() && index % 2 == 0;
            let order = Order {
                user: user_key.address(),
                inputToken: origin.token,
                inputAmount: U256::from(INPUT),
                destinationDomain: *domain,
                outputToken: *token,
                // Nobody takes an unprofitable order, so it stays open to claims without a bond.
                minOutputAmount: if unprofitable { INPUT } else { OUTPUT },
                recipient: keccak256(PrivateKeySigner::random().to_bytes()),
                exclusiveSolver: match solver {
                    Some(solver) => solver.key.address(),
                    None if unprofitable => Address::ZERO,
                    None => nobody,
                },
                nonce: U256::from(nonce),
                openDeadline: now + window,
                fillDeadline: now + window,
            };
            nonce += 1;
            planned.insert(origin.escrow.origin.intent_id(&order), behaviour);
            opening.push(confirm(
                submit(user.contract.open(order, Bytes::new())).await?,
            ));
        }
    }
    for result in futures::future::join_all(opening).await {
        result?;
    }
    tracing::info!(intents = planned.len(), "opened");

    // Wait until only the intents that need a timeout are left.
    let mut book = IntentBook::new(0, 0);
    let deadline = Instant::now() + Duration::from_secs(args.timeout);
    let waiting = |book: &IntentBook| {
        let unfinished = planned.iter().filter(|(id, behaviour)| {
            let status = book.intents.get(*id).map(|i| i.status);
            match expected(**behaviour) {
                Outcome::Settled => status != Some(Status::Settled),
                Outcome::SlashedForBadFill => status != Some(Status::Refunded),
                Outcome::SlashedForTimeout => status != Some(Status::Claimed),
                Outcome::Refunded => status != Some(Status::Open),
            }
        });
        unfinished.count()
    };
    loop {
        book.sync(&origin.escrow).await?;
        let left = waiting(&book);
        if left == 0 {
            break;
        }
        if Instant::now() > deadline {
            tracing::error!(left, "timed out");
            break;
        }
        tokio::time::sleep(POLL).await;
    }
    tracing::info!("fills processed, attacking");

    let mut results = Results::new();
    let stranger = origin.as_signer(PrivateKeySigner::random()).await?;
    let attacker = Attacker {
        escrow: &stranger,
        committee: &committee,
    };
    attack(&attacker, &book, &mut results).await?;
    let destination_attacks = attack_destinations(&chains, &solvers, &book).await?;
    let latency = latencies(&origin.escrow, &book).await?;

    // Let the timeouts pass.
    provider
        .anvil_increase_time(FILL_WINDOW + GRACE + 60)
        .await?;
    provider.anvil_mine(Some(1), None).await?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        book.sync(&origin.escrow).await?;
        let live = book.intents.values().filter(|i| outcome(i).is_none());
        if live.count() == 0 || Instant::now() > deadline {
            break;
        }
        tokio::time::sleep(POLL).await;
    }
    for service in &services {
        service.abort();
    }

    let mut report = Report {
        environment: "local test chains",
        intents: planned.len(),
        local_latency_seconds: latency,
        destination_attacks_rejected: destination_attacks.0,
        destination_attacks_total: destination_attacks.1,
        dropped_attestations: counters.dropped.load(Ordering::Relaxed),
        false_attestations: counters.lies.load(Ordering::Relaxed),
        services_killed: counters.kills.load(Ordering::Relaxed),
        ..Report::default()
    };
    for (name, (rejected, attempts)) in results {
        report.attacks_rejected += rejected;
        report.attacks_total += attempts;
        report
            .attacks
            .insert(name, format!("{rejected}/{attempts}"));
    }
    audit(&origin, &chains, &solvers, &planned, &book, &mut report).await?;
    report.run_seconds = started.elapsed().as_secs();
    Ok((report, origin.escrow.origin, book))
}

async fn attack(attacker: &Attacker<'_>, book: &IntentBook, results: &mut Results) -> Res<()> {
    let origin = &attacker.escrow.origin;
    let by_status = |status| {
        let matching = book.intents.iter().filter(move |(_, i)| i.status == status);
        matching.collect::<Vec<_>>()
    };
    let claimed = by_status(Status::Claimed);
    if claimed.len() < 2 {
        return Err("the replay attacks need two claimed intents".into());
    }
    for (n, (id, intent)) in claimed.iter().enumerate() {
        let other = claimed[(n + 1) % claimed.len()].1;
        let fill = valid_fill(origin, **id, intent);
        attacker
            .claimed(**id, intent, &fill, other, results)
            .await?;
    }
    for (id, intent) in by_status(Status::Open) {
        let fill = valid_fill(origin, *id, intent);
        attacker.open(intent, &fill, results).await?;
    }
    for (id, intent) in by_status(Status::Settled).into_iter().take(10) {
        let fill = valid_fill(origin, *id, intent);
        attacker.finished(intent, &fill, results).await?;
    }
    Ok(())
}

/// Second fills by the honest solver, and fills recorded in its name by another key. Returns
/// (rejected, attempted).
async fn attack_destinations(
    chains: &Chains,
    solvers: &[SolverAccount],
    book: &IntentBook,
) -> Res<(usize, usize)> {
    let honest = &solvers[0];
    let fillers = chains.fillers(honest.sui.as_ref());
    let (mut rejected, mut attempts) = (0, 0);
    for (domain, filler) in &fillers {
        let settled = book
            .intents
            .iter()
            .filter(|(_, i)| i.status == Status::Settled && i.order.destinationDomain == *domain);
        for (id, intent) in settled.take(5) {
            let request = FillRequest {
                intent_id: *id,
                output_token: intent.order.outputToken,
                amount: 1,
                recipient: intent.order.recipient,
            };
            attempts += 1;
            match filler.fill(&request, &honest.key).await {
                Err(hm_chains::ChainError::Rejected(_)) => rejected += 1,
                other => tracing::error!(intent = %id, ?other, "second fill not rejected"),
            }
        }
    }
    Ok((rejected, attempts))
}

/// Median and 95th percentile of open-to-settled time, from block timestamps.
async fn latencies(escrow: &Escrow, book: &IntentBook) -> Res<BTreeMap<u64, (u64, u64)>> {
    use alloy::providers::Provider;
    let provider = escrow.contract.provider();
    let mut samples: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for intent in book.intents.values() {
        let (Status::Settled, Some(open), Some(last)) =
            (intent.status, intent.open_tx, intent.last_tx)
        else {
            continue;
        };
        let mut times = [0; 2];
        for (time, tx) in times.iter_mut().zip([open, last]) {
            let receipt = provider.get_transaction_receipt(tx).await?;
            let number = receipt.and_then(|r| r.block_number).ok_or("no receipt")?;
            let block = provider.get_block_by_number(number.into()).await?;
            *time = block.ok_or("no block")?.header.timestamp;
        }
        let domain = intent.order.destinationDomain;
        samples
            .entry(domain)
            .or_default()
            .push(times[1].saturating_sub(times[0]));
    }
    Ok(samples
        .into_iter()
        .map(|(domain, mut s)| {
            s.sort_unstable();
            (domain, (s[(s.len() - 1) / 2], s[(s.len() - 1) * 95 / 100]))
        })
        .collect())
}

/// Compares every intent, payout and origin balance with the plan.
async fn audit(
    origin: &Origin,
    chains: &Chains,
    solvers: &[SolverAccount],
    planned: &HashMap<B256, Option<Behaviour>>,
    book: &IntentBook,
    report: &mut Report,
) -> Res<()> {
    let mut counts: HashMap<Outcome, usize> = HashMap::new();
    for (id, behaviour) in planned {
        let Some(intent) = book.intents.get(id) else {
            report.wrong_outcome += 1;
            continue;
        };
        let (actual, want) = (outcome(intent), expected(*behaviour));
        if actual != Some(want) {
            tracing::error!(intent = %id, ?actual, ?want, "wrong outcome");
            report.wrong_outcome += 1;
        }
        if let Some(actual) = actual {
            *counts.entry(actual).or_default() += 1;
        }
        let paid = match behaviour {
            Some(Behaviour::Honest | Behaviour::Late) => OUTPUT,
            Some(Behaviour::Underfill) => OUTPUT - 1,
            Some(Behaviour::WrongRecipient | Behaviour::Vanish) | None => 0,
        };
        let order = &intent.order;
        let received = chains
            .received(order.destinationDomain, order.recipient)
            .await?;
        if received != paid {
            tracing::error!(intent = %id, received, paid, "wrong payout");
            report.wrong_payouts += 1;
        }
    }

    let count = |o: Outcome| U256::from(counts.get(&o).copied().unwrap_or(0));
    let slashed = count(Outcome::SlashedForBadFill) + count(Outcome::SlashedForTimeout);
    let input = U256::from(INPUT);
    let user = anvil_key(1)?.address();
    let mut earned = Vec::new();
    for solver in solvers {
        earned.push(origin.balance(origin.token, solver.key.address()).await?);
    }
    let escrow = origin.escrow.origin.escrow;
    let checks = [
        (
            "escrow balance",
            origin.balance(origin.token, escrow).await?,
            U256::ZERO,
        ),
        (
            "user refunds",
            origin.balance(origin.token, user).await?,
            input * (slashed + count(Outcome::Refunded)),
        ),
        (
            "solver earnings",
            total(earned),
            input * count(Outcome::Settled),
        ),
        (
            "bonds paid to the user",
            origin.balance(origin.stake, user).await?,
            U256::from(BOND) * slashed,
        ),
    ];
    for (what, actual, want) in checks {
        if actual != want {
            let error = format!("{what}: {actual}, expected {want}");
            report.accounting_errors.push(error);
        }
    }
    report.outcomes = counts.into_iter().collect();
    Ok(())
}
