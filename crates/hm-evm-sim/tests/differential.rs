//! Compares the native pool math with the bytecode of mainnet pools, run in revm on random state.
#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::collections::BTreeMap;

use alloy::primitives::{Address, B256, Bytes, I256, U256, address, bytes, keccak256, uint};
use hm_evm_sim::v3::{MAX_TICK, Pool, Tick, sqrt_price_at};
use hm_evm_sim::{v2, vm::Vm};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use serde_json::Value;

/// Cases for v2, and for all v3 tiers together. `HM_CASES` runs fewer while developing.
const CASES: u32 = 12_000;
const NOW: u32 = 1_796_474_003;
const USDC: Address = address!("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
const WETH: Address = address!("0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2");
const PROBE: Address = address!("0x00000000000000000000000000000000000b0b01");
const CALLER: Address = address!("0x00000000000000000000000000000000000ca11e");
/// Answers every call with storage slot 0.
const TOKEN: Bytes = bytes!("5f545f5260205ff3");
/// Called by `CALLER`: forwards the call to the pool in slot 0 and returns or reverts like it. Called
/// by the pool (the swap callback): reverts with the first two arguments, which are the amounts.
///
/// CALLER PUSH3 0x0ca11e EQ PUSH1 0x13 JUMPI | CODE: PUSH1 0x40 PUSH1 4 PUSH0 CALLDATACOPY PUSH1 0x40
/// PUSH0 REVERT | JUMPDEST CALLDATASIZE PUSH0 PUSH0 CALLDATACOPY PUSH0 PUSH0 CALLDATASIZE PUSH0 PUSH0
/// PUSH0 SLOAD GAS CALL RETURNDATASIZE PUSH0 PUSH0 RETURNDATACOPY PUSH1 0x2b JUMPI RETURNDATASIZE
/// PUSH0 REVERT JUMPDEST RETURNDATASIZE PUSH0 RETURN
const PROBE_CODE: Bytes = bytes!(
    "33620ca11e14601357604060045f3760405ffd5b365f5f375f5f365f5f5f545af13d5f5f3e602b573d5ffd5b3d5ff3"
);

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/pool-code.json")).unwrap()
}

fn base(pool: &Value) -> (Vm, Address) {
    let mut vm = Vm::new(31337, 26_564_000, u64::from(NOW));
    // The longest walks through an empty pool need more than a mainnet transaction may use.
    vm.gas_limit = 200_000_000;
    let address: Address = pool["address"].as_str().unwrap().parse().unwrap();
    let code: Bytes = pool["code"].as_str().unwrap().parse().unwrap();
    vm.set_account(address, code, U256::ZERO, 1);
    for token in [USDC, WETH] {
        vm.set_account(token, TOKEN, U256::ZERO, 1);
        vm.set_storage(token, U256::ZERO, U256::ONE).unwrap();
    }
    vm.set_account(PROBE, PROBE_CODE, U256::ZERO, 1);
    vm.set_storage(PROBE, U256::ZERO, U256::from_be_slice(address.as_slice()))
        .unwrap();
    (vm, address)
}

fn runner(cases: u32) -> TestRunner {
    TestRunner::new(Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    })
}

/// Values of all magnitudes up to `bits` bits.
fn magnitude(bits: u32) -> impl Strategy<Value = U256> {
    between(1, bits)
}

fn between(low: u32, high: u32) -> impl Strategy<Value = U256> {
    (low..=high, any::<u128>()).prop_map(|(bits, seed)| {
        let top = U256::ONE << (bits - 1);
        top | (U256::from(seed) & (top - U256::ONE))
    })
}

#[test]
fn v2_quotes_are_the_most_the_pair_pays() {
    let fixture = fixture();
    let (vm, pair) = base(&fixture["v2"]);
    let strategy = (
        magnitude(111),
        magnitude(111),
        magnitude(110),
        any::<bool>(),
    );
    let compared = Cell::new(0u32);
    runner(CASES * 3 / 2)
        .run(
            &strategy,
            |(reserve0, reserve1, amount_in, zero_for_one)| {
                let mut vm = vm.clone();
                let packed = reserve0 | reserve1 << 112 | U256::from(NOW) << 224;
                for (slot, value) in [
                    (6u64, U256::from_be_slice(USDC.as_slice())),
                    (7, U256::from_be_slice(WETH.as_slice())),
                    (8, packed),
                    (12, U256::ONE),
                ] {
                    vm.set_storage(pair, U256::from(slot), value).unwrap();
                }
                let (r_in, r_out) = if zero_for_one {
                    (reserve0, reserve1)
                } else {
                    (reserve1, reserve0)
                };
                let out = v2::amount_out(amount_in, r_in, r_out).unwrap();
                // The pair compares its balances after the payout with the old reserves.
                let mut pays = |out: U256| {
                    let (t_in, t_out) = if zero_for_one {
                        (USDC, WETH)
                    } else {
                        (WETH, USDC)
                    };
                    vm.set_storage(t_in, U256::ZERO, r_in + amount_in).unwrap();
                    vm.set_storage(t_out, U256::ZERO, r_out - out).unwrap();
                    let (out0, out1) = if zero_for_one {
                        (U256::ZERO, out)
                    } else {
                        (out, U256::ZERO)
                    };
                    // swap(uint256,uint256,address,bytes)
                    let mut data = keccak256("swap(uint256,uint256,address,bytes)")[..4].to_vec();
                    data.extend(out0.to_be_bytes::<32>());
                    data.extend(out1.to_be_bytes::<32>());
                    data.extend(CALLER.into_word());
                    data.extend(U256::from(128).to_be_bytes::<32>());
                    data.extend([0; 32]);
                    vm.call(CALLER, pair, data.into(), false).unwrap().success
                };
                // A pair doesn't pay zero, and never its whole reserve. Such cases don't count.
                if !out.is_zero() && out + U256::ONE < r_out {
                    prop_assert!(pays(out), "refused the quote {}", out);
                    compared.set(compared.get() + 1);
                }
                if out + U256::ONE < r_out {
                    prop_assert!(!pays(out + U256::ONE), "would pay more than {}", out);
                }
                Ok(())
            },
        )
        .unwrap();
    println!(
        "{} quotes paid by the pair, one unit more refused",
        compared.get()
    );
    assert!(compared.get() >= 10_000);
}

fn mapping(key: i64, slot: u64) -> U256 {
    let mut bytes = [0; 64];
    bytes[..32].copy_from_slice(&I256::try_from(key).unwrap().to_be_bytes::<32>());
    bytes[56..].copy_from_slice(&slot.to_be_bytes());
    U256::from_be_bytes(keccak256(bytes).0)
}

#[derive(Debug, Clone)]
struct Case {
    /// Current price between ticks: the tick and how far to the next, in 1/2^32.
    tick: i32,
    within: u32,
    /// Lower edge from the current tick and width, in spacings, and liquidity.
    positions: Vec<(i32, i32, U256)>,
    /// Liquidity over the whole range, in 15 of 16 cases. Without it a swap walks through thousands
    /// of empty bitmap words to the price limit, which is allowed but not what swaps usually do.
    base: Option<U256>,
    amount: U256,
    zero_for_one: bool,
}

fn cases() -> impl Strategy<Value = Case> {
    let position = (-600i32..400, 1i32..900, magnitude(105));
    (
        -300_000i32..300_000,
        any::<u32>(),
        prop::collection::vec(position, 0..7),
        prop::option::weighted(15.0 / 16.0, between(85, 105)),
        prop_oneof![magnitude(110), between(75, 105)],
        any::<bool>(),
    )
        .prop_map(
            |(tick, within, positions, base, amount, zero_for_one)| Case {
                tick,
                within,
                positions,
                base,
                amount,
                zero_for_one,
            },
        )
}

fn pool(case: &Case, fee: u32, spacing: i32) -> (Pool, BTreeMap<i32, (u128, i128)>) {
    let mut ticks: BTreeMap<i32, (u128, i128)> = BTreeMap::new();
    let mut liquidity = 0u128;
    let near = case.positions.iter().map(|(from, width, l)| {
        let low = (case.tick.div_euclid(spacing) + from) * spacing;
        (low, low + width * spacing, *l)
    });
    let edge = MAX_TICK / spacing * spacing;
    for (low, high, l) in near.chain(case.base.map(|l| (-edge, edge, l))) {
        let l: u128 = l.to();
        if low < -MAX_TICK || high > MAX_TICK {
            continue;
        }
        for (tick, net) in [(low, l as i128), (high, -(l as i128))] {
            let entry = ticks.entry(tick).or_default();
            entry.0 += l;
            entry.1 += net;
        }
        if (low..high).contains(&case.tick) {
            liquidity += l;
        }
    }
    let price = sqrt_price_at(case.tick).unwrap();
    let step = sqrt_price_at(case.tick + 1).unwrap() - price;
    let pool = Pool {
        fee,
        spacing,
        sqrt_price: price + ((step * U256::from(case.within)) >> 32),
        tick: case.tick,
        liquidity,
        ticks: ticks
            .iter()
            .map(|(index, (gross, net))| Tick {
                index: *index,
                net: *net,
                gross: *gross,
            })
            .collect(),
        known: (-MAX_TICK, MAX_TICK),
    };
    (pool, ticks)
}

fn write_pool(vm: &mut Vm, at: Address, pool: &Pool, ticks: &BTreeMap<i32, (u128, i128)>) {
    let tick = U256::from(pool.tick.cast_unsigned() & 0xff_ffff);
    // One observation, not locked.
    let slot0 =
        pool.sqrt_price | tick << 160 | U256::ONE << 200 | U256::ONE << 216 | U256::ONE << 240;
    vm.set_storage(at, U256::ZERO, slot0).unwrap();
    vm.set_storage(at, uint!(4_U256), U256::from(pool.liquidity))
        .unwrap();
    vm.set_storage(at, uint!(8_U256), U256::from(NOW) | U256::ONE << 248)
        .unwrap();
    let mut words: BTreeMap<i32, U256> = BTreeMap::new();
    for (index, (gross, net)) in ticks {
        let slot = mapping(i64::from(*index), 5);
        vm.set_storage(
            at,
            slot,
            U256::from(*gross) | U256::from(net.cast_unsigned()) << 128,
        )
        .unwrap();
        vm.set_storage(at, slot + uint!(3_U256), U256::ONE << 248)
            .unwrap();
        let compressed = index / pool.spacing;
        let bit = usize::try_from(compressed & 255).unwrap();
        *words.entry(compressed >> 8).or_default() |= U256::ONE << bit;
    }
    for (word, bits) in words {
        vm.set_storage(at, mapping(i64::from(word), 6), bits)
            .unwrap();
    }
}

/// A quarter of the cases, on the mainnet pool of one fee tier.
fn v3_swaps_match(name: &str) {
    let fixture = fixture();
    let entry = &fixture[name];
    let fee = u32::try_from(entry["fee"].as_u64().unwrap()).unwrap();
    let spacing = i32::try_from(entry["tickSpacing"].as_i64().unwrap()).unwrap();
    let (vm, address) = base(entry);
    let cases_run = std::env::var("HM_CASES").map_or(CASES / 4, |n| n.parse().unwrap());
    let gas = Cell::new(0u64);
    let (swaps, crossings) = (Cell::new(0u32), Cell::new(0u32));
    runner(cases_run)
        .run(&cases(), |case| {
            let (pool, ticks) = pool(&case, fee, spacing);
            let mut vm = vm.clone();
            write_pool(&mut vm, address, &pool, &ticks);
            let limit = if case.zero_for_one {
                hm_evm_sim::v3::MIN_SQRT_PRICE + U256::ONE
            } else {
                hm_evm_sim::v3::MAX_SQRT_PRICE - U256::ONE
            };
            let mut data = keccak256("swap(address,bool,int256,uint160,bytes)")[..4].to_vec();
            data.extend(PROBE.into_word());
            data.extend(B256::from(U256::from(u8::from(case.zero_for_one))));
            data.extend(case.amount.to_be_bytes::<32>());
            data.extend(limit.to_be_bytes::<32>());
            data.extend(U256::from(160).to_be_bytes::<32>());
            data.extend([0; 32]);
            let outcome = vm.call(CALLER, PROBE, data.into(), false).unwrap();
            prop_assert!(!outcome.success, "the probe always reverts");
            gas.set(gas.get() + outcome.gas_used);
            let native = pool.swap(case.zero_for_one, case.amount);
            // 64 bytes are the amounts. Everything else is the pool's own revert.
            let contract = (outcome.output.len() == 64).then(|| {
                let delta0 = I256::try_from_be_slice(&outcome.output[..32]).unwrap();
                let delta1 = I256::try_from_be_slice(&outcome.output[32..]).unwrap();
                let (paid, got) = if case.zero_for_one {
                    (delta0, delta1)
                } else {
                    (delta1, delta0)
                };
                (paid.into_raw(), (-got).into_raw())
            });
            prop_assert_eq!(
                native.map(|s| (s.amount_in, s.amount_out)),
                contract,
                "gas {} of {}, output {}",
                outcome.gas_used,
                vm.gas_limit,
                outcome.output
            );
            swaps.set(swaps.get() + u32::from(contract.is_some()));
            let crossed = native.is_some_and(|s| s.liquidity != pool.liquidity);
            crossings.set(crossings.get() + u32::from(crossed));
            Ok(())
        })
        .unwrap();
    let (swaps, crossings) = (swaps.get(), crossings.get());
    println!(
        "{name}: {swaps} swaps, {crossings} ending with other liquidity, {} gas on average",
        gas.get() / u64::from(cases_run)
    );
    assert!(swaps > cases_run * 9 / 10 && crossings > cases_run / 10);
}

#[test]
fn v3_swaps_match_the_pool_at_fee_100() {
    v3_swaps_match("v3-100");
}

#[test]
fn v3_swaps_match_the_pool_at_fee_500() {
    v3_swaps_match("v3-500");
}

#[test]
fn v3_swaps_match_the_pool_at_fee_3000() {
    v3_swaps_match("v3-3000");
}

#[test]
fn v3_swaps_match_the_pool_at_fee_10000() {
    v3_swaps_match("v3-10000");
}
