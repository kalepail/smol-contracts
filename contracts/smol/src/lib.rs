#![no_std]
// Token amounts are written in stroops grouped as `<whole units>_<7 decimals>`.
#![allow(clippy::inconsistent_digit_grouping)]

use crate::comet::{Args as CometArgs, FeeRecipient, FeeRule};
use soroban_sdk::{
    Address, Bytes, BytesN, ContractExecutable, Env, Executable, Symbol, Vec, contract,
    contracterror, contractevent, contractimpl, contracttype, panic_with_error, token, vec,
};

/// Comet AMM pool interface, generated from the verified live mainnet pool Wasm
/// (`ext/comet.wasm`, SHA-256 pinned below and re-checked by `scripts/verify-ext-wasm.sh`).
#[allow(clippy::too_many_arguments)]
mod comet {
    soroban_sdk::contractimport!(
        file = "../../ext/comet.wasm",
        sha256 = "61e1fc5401a7b22418c2bd3bc5bd2c07241e4dae098c587c89f3f666aca12e37"
    );
}

// ---------------------------------------------------------------------------
// Storage layout.
//
// Instance keys are raw `Symbol`s, exactly as written by the live v1 factory, so an
// in-place upgrade reads the existing state. Never replace them with a
// `#[contracttype]` enum: `DataKey::Admin` encodes as `Vec[Symbol("Admin")]`, a
// different key.
//
//   "admin"          Address     issuer / hot mint co-signer (v1)
//   "comet_wasm"     BytesN<32>  Comet pool Wasm hash (v1)
//   "base_asset"     Address     KALE SAC (v1)
//   "owner"          Address     upgrade/config authority (new; unset = falls back to "admin")
//   "pending_owner"  Address     proposed owner awaiting `accept_owner` (new)
//
// Persistent: ("coined", sac_address) -> true, set when the factory mints a SAC (new).
//
// Role invariants: `owner != admin` and `pending_owner != admin`. No CON-2 entrypoint
// can break them. Only v1 code can, by rotating `admin` while rolled back; CON-2 then
// refuses `upgrade` and any `update` that leaves `admin == owner` until the roles are
// separated again. `upgrade` to the v1 Wasm removes "pending_owner" (v1 cannot see or
// guard it), so a key nominated before a rollback needs a fresh proposal afterwards.
// `update` still voids a proposal for an outgoing admin, as defense in depth.
// ---------------------------------------------------------------------------

const ADMIN: &str = "admin";
const COMET_WASM: &str = "comet_wasm";
const BASE_ASSET: &str = "base_asset";
const OWNER: &str = "owner";
const PENDING_OWNER: &str = "pending_owner";
const COINED: &str = "coined";

/// SHA-256 of the live v1 factory Wasm (`ext/smol_v1.wasm`), the documented rollback
/// target. v1 gives sole upgrade authority to `admin`, so rolling back to it also requires
/// the admin's signature (see `upgrade`).
const V1_WASM_HASH: [u8; 32] = [
    0x11, 0x99, 0x11, 0x7e, 0x0b, 0xd8, 0x0b, 0x2a, 0x48, 0x63, 0x98, 0x4c, 0x82, 0x6c, 0x89, 0x32,
    0x6d, 0xff, 0x65, 0x03, 0x81, 0x40, 0x7f, 0x27, 0xef, 0x54, 0x85, 0xd5, 0xf0, 0x46, 0x89, 0x25,
];

/// Ledgers per day at a 5 second close time.
const DAY_IN_LEDGERS: u32 = 17_280;
/// Entries are re-extended to the network maximum TTL once they have aged this much.
const TTL_BUMP_WINDOW: u32 = 30 * DAY_IN_LEDGERS;

// Coin economics (unchanged from v1).
const COIN_AMOUNT: i128 = 10_000_000_0000000; // 10M minted to the creator
const POOL_COIN_AMOUNT: i128 = 990_000_000_0000000; // 990M seeded into the pool
const MINT_FEE: i128 = 100_0000000; // 100 KALE, also the pool's initial KALE balance
const POOL_WEIGHT: i128 = 50_00000; // 50/50
const MIN_FEE: i128 = 5_00000; // 5%
const MAX_FEE: i128 = 95_00000; // 95%
const HIGH_UTIL_BALANCE: i128 = 70_000_0000000; // 70,000 KALE

/// Contract errors. The numbering is stable: never renumber or reuse a value.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    /// A required instance value (`admin`, `comet_wasm` or `base_asset`) is missing.
    NotInitialized = 1,
    /// The call would let one key hold the `admin` role together with the `owner` or
    /// `pending_owner` role, or (after a v1 rollback) one key already holds `admin` and
    /// `owner` and the call does not separate them.
    Unauthorized = 2,
    /// Batch input vectors have different lengths.
    InvalidVectorLen = 3,
    /// Batch input vectors are empty.
    EmptyBatch = 4,
    /// `token_amount_in` must be greater than zero.
    InvalidAmount = 5,
    /// The SAC's administrator is not the factory `admin`.
    SacAdminMismatch = 6,
    /// This factory has already minted this SAC.
    AlreadyCoined = 7,
    /// `accept_owner` was called with no pending owner.
    NoPendingOwner = 8,
    /// A minimum output is negative, or a leg delivered less than its minimum to the user.
    InvalidSlippage = 9,
    /// A `tokens_out` entry is the base asset or is not a Stellar Asset Contract.
    InvalidToken = 10,
}

/// Current factory configuration, as returned by `get_config`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Config {
    /// Issuer and hot mint co-signer.
    pub admin: Address,
    /// Upgrade and configuration authority. While unset, `admin` holds that authority.
    pub owner: Option<Address>,
    /// Proposed owner that has not yet called `accept_owner`.
    pub pending_owner: Option<Address>,
    /// Comet pool Wasm hash.
    pub comet_wasm: BytesN<32>,
    /// Base asset (KALE) SAC.
    pub base_asset: Address,
}

/// `update` changed the configuration. Carries the resulting values.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigUpdated {
    pub admin: Address,
    pub owner: Option<Address>,
    pub pending_owner: Option<Address>,
    pub comet_wasm: BytesN<32>,
    pub base_asset: Address,
}

/// A new owner was proposed and must call `accept_owner`.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerProposed {
    #[topic]
    pub pending_owner: Address,
    pub proposed_by: Address,
}

/// The pending owner accepted and is now the owner.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerAccepted {
    #[topic]
    pub owner: Address,
    pub previous_owner: Option<Address>,
}

/// The factory's code was replaced.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Upgraded {
    pub wasm_hash: BytesN<32>,
}

/// A SAC was minted and its Comet pool deployed.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Coined {
    #[topic]
    pub sac: Address,
    #[topic]
    pub user: Address,
    pub pool: Address,
}

/// A batch of KALE-in swaps completed. `amounts_out[i]` is the user's measured balance
/// increase in `tokens_out[i]` during leg `i`, not the amount the pool reported.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchSwapped {
    #[topic]
    pub user: Address,
    pub token_amount_in: i128,
    pub comet_addresses: Vec<Address>,
    pub amounts_out: Vec<i128>,
}

#[contract]
pub struct Contract;

// NOTE: `admin` must be the issuer in `asset_bytes`; `coin_it` checks that it is the SAC
// administrator, so only the admin can mint through this contract.
//
// The six v1 entrypoints keep their exact names, parameters and return types (and no doc
// comments, which are part of the spec); `scripts/check-spec-parity.py --superset` checks
// that their spec entries are byte-identical to the live v1 Wasm.

#[contractimpl]
impl Contract {
    pub fn __constructor(env: Env, admin: Address, comet_wasm: BytesN<32>, base_asset: Address) {
        let storage = env.storage().instance();
        storage.set(&key(&env, ADMIN), &admin);
        storage.set(&key(&env, COMET_WASM), &comet_wasm);
        storage.set(&key(&env, BASE_ASSET), &base_asset);
    }

    // Requires the owner (or the admin while no owner is set). Rotating the admin while no
    // owner is set first pins the owner to the current (authorizing) admin, so a new hot
    // key never inherits upgrade authority. The new admin must not be the owner or the
    // pending owner, and while one key holds both roles (only after a v1 rollback) an
    // update must rotate the admin away from it.
    pub fn update(
        env: Env,
        new_admin: Option<Address>,
        new_comet_wasm: Option<BytesN<32>>,
        new_base_asset: Option<Address>,
    ) {
        extend_instance_ttl(&env);

        let mut admin = read_admin(&env);
        let mut owner = read_owner(&env);
        owner
            .clone()
            .unwrap_or_else(|| admin.clone())
            .require_auth();

        let mut pending_owner = read_pending_owner(&env);
        let storage = env.storage().instance();

        if let Some(new_admin) = new_admin {
            // A pending owner never becomes the admin: its proposal would otherwise stay open
            // and become acceptable again once that key is rotated out.
            if pending_owner.as_ref() == Some(&new_admin) {
                panic_with_error!(&env, Error::Unauthorized);
            }
            if new_admin != admin {
                if owner.is_none() {
                    storage.set(&key(&env, OWNER), &admin);
                    owner = Some(admin.clone());
                }
                // A proposal for the outgoing admin is void: a key that served as admin
                // needs a fresh proposal. (Rollback to v1 already removes proposals; this
                // covers any other code that could rotate the admin.)
                if pending_owner.as_ref() == Some(&admin) {
                    storage.remove(&key(&env, PENDING_OWNER));
                    pending_owner = None;
                }
                storage.set(&key(&env, ADMIN), &new_admin);
                admin = new_admin;
            }
        }

        // The admin never holds the owner role. This rejects making the owner the admin and,
        // after a v1 rollback that left one key in both roles, any update that does not
        // rotate the admin away from it.
        if owner.as_ref() == Some(&admin) {
            panic_with_error!(&env, Error::Unauthorized);
        }

        if let Some(new_comet_wasm) = new_comet_wasm {
            storage.set(&key(&env, COMET_WASM), &new_comet_wasm);
        }

        if let Some(new_base_asset) = new_base_asset {
            storage.set(&key(&env, BASE_ASSET), &new_base_asset);
        }

        ConfigUpdated {
            admin,
            owner,
            pending_owner,
            comet_wasm: read_comet_wasm(&env),
            base_asset: read_base_asset(&env),
        }
        .publish(&env);
    }

    // Requires the owner (or the admin while no owner is set). Fails while one key holds
    // both roles (only after a v1 rollback): separate them first with `update` or
    // `propose_owner`/`accept_owner`. Rolling back to the live v1 Wasm also requires the
    // admin, because v1 makes the admin the sole upgrade authority, and removes any open
    // ownership proposal (with or without an owner set): v1 cannot see it, so a key could
    // serve as v1 admin, be retired there, and accept the stale proposal after a
    // re-upgrade. A nominee needs a fresh proposal once CON-2 is back.
    pub fn upgrade(env: Env, wasm_hash: BytesN<32>) {
        extend_instance_ttl(&env);

        let admin = read_admin(&env);
        let to_v1 = wasm_hash == BytesN::from_array(&env, &V1_WASM_HASH);
        match read_owner(&env) {
            None => admin.require_auth(),
            Some(owner) => {
                owner.require_auth();
                if owner == admin {
                    panic_with_error!(&env, Error::Unauthorized);
                }
                if to_v1 {
                    admin.require_auth();
                }
            }
        }

        if to_v1 {
            let storage = env.storage().instance();
            let pending_owner = key(&env, PENDING_OWNER);
            if storage.has(&pending_owner) {
                storage.remove(&pending_owner);
            }
        }

        env.deployer()
            .update_current_contract(ContractExecutable::Wasm(wasm_hash.clone()));

        Upgraded { wasm_hash }.publish(&env);
    }

    // No slippage limit (v1 ABI); prefer `swap_them_in_v2`. Inputs must be non-empty and
    // of equal length, `token_amount_in` positive, and every `tokens_out` entry a SAC
    // other than the base asset.
    pub fn swap_them_in(
        env: Env,
        user: Address,
        comet_addresses: Vec<Address>,
        tokens_out: Vec<Address>,
        token_amount_in: i128,
        fee_recipients: Option<Vec<FeeRecipient>>,
    ) {
        extend_instance_ttl(&env);

        user.require_auth();

        swap_many(
            &env,
            &user,
            &comet_addresses,
            &tokens_out,
            token_amount_in,
            None,
            &fee_recipients,
        );
    }

    // Results are returned in reverse input order (v1 ABI); prefer `coin_batch`. Inputs
    // must be non-empty and of equal length.
    pub fn coin_them(
        env: Env,
        user: Address,
        asset_bytes: Vec<Bytes>,
        salts: Vec<BytesN<32>>,
        fee_rules: Vec<Option<FeeRule>>,
    ) -> Vec<(Address, Address)> {
        extend_instance_ttl(&env);

        coin_many(&env, &user, &asset_bytes, &salts, &fee_rules, false)
    }

    pub fn coin_it(
        env: Env,
        user: Address,
        asset_bytes: Bytes,
        salt: BytesN<32>,
        fee_rule: Option<FeeRule>,
    ) -> (Address, Address) {
        extend_instance_ttl(&env);

        user.require_auth();

        let admin = read_admin(&env);

        admin.require_auth();

        coin_it(&env, &user, &admin, &asset_bytes, &salt, &fee_rule)
    }

    /// Mint a batch of SACs and deploy their pools. Returns `(sac, pool)` pairs in input
    /// order. Requires the user's and the admin's authorization. All three vectors must be
    /// non-empty and of equal length; the whole batch fails if any item fails.
    pub fn coin_batch(
        env: Env,
        user: Address,
        asset_bytes: Vec<Bytes>,
        salts: Vec<BytesN<32>>,
        fee_rules: Vec<Option<FeeRule>>,
    ) -> Vec<(Address, Address)> {
        extend_instance_ttl(&env);

        coin_many(&env, &user, &asset_bytes, &salts, &fee_rules, true)
    }

    /// Buy each `tokens_out[i]` from `comet_addresses[i]` with `token_amount_in` of the base
    /// asset, failing unless every leg delivers at least `min_amounts_out[i]` to the user.
    /// `amount_out` is measured as the user's balance increase in `tokens_out[i]`, which
    /// must be a Stellar Asset Contract other than the base asset; it is never taken from
    /// the pool. `spot_price_after` is reported by the pool. Returns the
    /// `(amount_out, spot_price_after)` of each leg in input order.
    pub fn swap_them_in_v2(
        env: Env,
        user: Address,
        comet_addresses: Vec<Address>,
        tokens_out: Vec<Address>,
        token_amount_in: i128,
        min_amounts_out: Vec<i128>,
        fee_recipients: Option<Vec<FeeRecipient>>,
    ) -> Vec<(i128, i128)> {
        extend_instance_ttl(&env);

        user.require_auth();

        swap_many(
            &env,
            &user,
            &comet_addresses,
            &tokens_out,
            token_amount_in,
            Some(&min_amounts_out),
            &fee_recipients,
        )
    }

    /// Propose a new owner (upgrade and configuration authority). Requires the current
    /// owner, or the admin while no owner is set. Takes effect when `new_owner` calls
    /// `accept_owner`. `new_owner` must not be the admin.
    pub fn propose_owner(env: Env, new_owner: Address) {
        extend_instance_ttl(&env);

        let admin = read_admin(&env);
        let proposed_by = read_owner(&env).unwrap_or_else(|| admin.clone());
        proposed_by.require_auth();

        if new_owner == admin {
            panic_with_error!(&env, Error::Unauthorized);
        }

        env.storage()
            .instance()
            .set(&key(&env, PENDING_OWNER), &new_owner);

        OwnerProposed {
            pending_owner: new_owner,
            proposed_by,
        }
        .publish(&env);
    }

    /// Accept a pending ownership proposal. Requires the pending owner's authorization.
    /// From then on only the owner can call `update`, `upgrade` and `propose_owner`.
    pub fn accept_owner(env: Env) {
        extend_instance_ttl(&env);

        let pending_owner = read_pending_owner(&env)
            .unwrap_or_else(|| panic_with_error!(&env, Error::NoPendingOwner));
        pending_owner.require_auth();

        if pending_owner == read_admin(&env) {
            panic_with_error!(&env, Error::Unauthorized);
        }

        let previous_owner = read_owner(&env);
        let storage = env.storage().instance();
        storage.set(&key(&env, OWNER), &pending_owner);
        storage.remove(&key(&env, PENDING_OWNER));

        OwnerAccepted {
            owner: pending_owner,
            previous_owner,
        }
        .publish(&env);
    }

    /// Read the current configuration.
    pub fn get_config(env: Env) -> Config {
        Config {
            admin: read_admin(&env),
            owner: read_owner(&env),
            pending_owner: read_pending_owner(&env),
            comet_wasm: read_comet_wasm(&env),
            base_asset: read_base_asset(&env),
        }
    }
}

fn key(env: &Env, name: &str) -> Symbol {
    Symbol::new(env, name)
}

fn read_admin(env: &Env) -> Address {
    env.storage()
        .instance()
        .get(&key(env, ADMIN))
        .unwrap_or_else(|| panic_with_error!(env, Error::NotInitialized))
}

fn read_comet_wasm(env: &Env) -> BytesN<32> {
    env.storage()
        .instance()
        .get(&key(env, COMET_WASM))
        .unwrap_or_else(|| panic_with_error!(env, Error::NotInitialized))
}

fn read_base_asset(env: &Env) -> Address {
    env.storage()
        .instance()
        .get(&key(env, BASE_ASSET))
        .unwrap_or_else(|| panic_with_error!(env, Error::NotInitialized))
}

fn read_owner(env: &Env) -> Option<Address> {
    env.storage().instance().get(&key(env, OWNER))
}

fn read_pending_owner(env: &Env) -> Option<Address> {
    env.storage().instance().get(&key(env, PENDING_OWNER))
}

/// `(threshold, extend_to)` in ledgers: extend to the network maximum once an entry's TTL
/// has dropped more than `TTL_BUMP_WINDOW` below it.
fn ttl_window(env: &Env) -> (u32, u32) {
    let extend_to = env.storage().max_ttl();
    (extend_to.saturating_sub(TTL_BUMP_WINDOW), extend_to)
}

/// Extend the TTL of this contract's instance and code entries.
fn extend_instance_ttl(env: &Env) {
    let (threshold, extend_to) = ttl_window(env);
    env.storage().instance().extend_ttl(threshold, extend_to);
}

fn coined_key(env: &Env, sac_address: &Address) -> (Symbol, Address) {
    (key(env, COINED), sac_address.clone())
}

/// Checks that the batch vectors have the same, non-zero length and returns it.
fn batch_len(env: &Env, len: u32, others: &[u32]) -> u32 {
    if others.iter().any(|other| *other != len) {
        panic_with_error!(env, Error::InvalidVectorLen);
    }
    if len == 0 {
        panic_with_error!(env, Error::EmptyBatch);
    }
    len
}

fn coin_many(
    env: &Env,
    user: &Address,
    asset_bytes: &Vec<Bytes>,
    salts: &Vec<BytesN<32>>,
    fee_rules: &Vec<Option<FeeRule>>,
    input_order: bool,
) -> Vec<(Address, Address)> {
    user.require_auth();

    let admin = read_admin(env);

    admin.require_auth();

    batch_len(env, asset_bytes.len(), &[salts.len(), fee_rules.len()]);

    let mut results = Vec::new(env);

    for ((asset_bytes_ref, salt_ref), fee_rule_ref) in
        asset_bytes.iter().zip(salts.iter()).zip(fee_rules.iter())
    {
        let pair = coin_it(
            env,
            user,
            &admin,
            &asset_bytes_ref,
            &salt_ref,
            &fee_rule_ref,
        );
        if input_order {
            results.push_back(pair);
        } else {
            results.push_front(pair);
        }
    }

    results
}

fn coin_it(
    env: &Env,
    user: &Address,
    admin: &Address,
    asset_bytes: &Bytes,
    salt: &BytesN<32>,
    fee_rule: &Option<FeeRule>,
) -> (Address, Address) {
    let comet_wasm = read_comet_wasm(env);
    let base_asset = read_base_asset(env);

    let sac_deployer = env.deployer().with_stellar_asset(asset_bytes.clone());
    let sac_address = sac_deployer.deployed_address();

    // One mint per SAC. Keyed by the derived SAC address (canonical per asset), and never
    // by SAC existence: deploying a SAC is permissionless, so a pre-deployed, unminted SAC
    // must still be coinable. SACs minted before this marker existed have no marker.
    let marker = coined_key(env, &sac_address);
    let persistent = env.storage().persistent();
    if persistent.has(&marker) {
        panic_with_error!(env, Error::AlreadyCoined);
    }

    if sac_address.executable().is_none() {
        sac_deployer.deploy();
    }

    let sac_client = token::StellarAssetClient::new(env, &sac_address);

    // The SAC administrator must be the factory admin: it receives the mint fee and
    // controls the pool. Read once.
    let sac_admin = sac_client.admin();
    if sac_admin != *admin {
        panic_with_error!(env, Error::SacAdminMismatch);
    }

    // Mint tokens to the user (creator)
    sac_client.mint(user, &COIN_AMOUNT);

    // Pay the mint fee to the admin
    token::Client::new(env, &base_asset).transfer(user, &sac_admin, &MINT_FEE);

    // Deploy the new AMM pool
    let comet_address = env
        .deployer()
        .with_current_contract(salt.clone())
        .deploy_contract(
            ContractExecutable::Wasm(comet_wasm),
            CometArgs::__constructor(
                &sac_admin,
                &vec![env, sac_address.clone(), base_asset.clone()],
                &vec![env, POOL_WEIGHT, POOL_WEIGHT],
                &vec![env, POOL_COIN_AMOUNT, MINT_FEE],
                &MIN_FEE,
                &MAX_FEE,
                &base_asset,        // tracked token
                &MINT_FEE,          // low util balance
                &HIGH_UTIL_BALANCE, // high util balance
                fee_rule,
            ),
        );

    persistent.set(&marker, &true);
    let (threshold, extend_to) = ttl_window(env);
    persistent.extend_ttl(&marker, threshold, extend_to);

    Coined {
        sac: sac_address.clone(),
        user: user.clone(),
        pool: comet_address.clone(),
    }
    .publish(env);

    (sac_address, comet_address)
}

fn swap_many(
    env: &Env,
    user: &Address,
    comet_addresses: &Vec<Address>,
    tokens_out: &Vec<Address>,
    token_amount_in: i128,
    min_amounts_out: Option<&Vec<i128>>,
    fee_recipients: &Option<Vec<FeeRecipient>>,
) -> Vec<(i128, i128)> {
    let len = comet_addresses.len();
    let min_len = min_amounts_out.map_or(len, |m| m.len());
    batch_len(env, len, &[tokens_out.len(), min_len]);

    if token_amount_in <= 0 {
        panic_with_error!(env, Error::InvalidAmount);
    }
    if let Some(min_amounts_out) = min_amounts_out
        && min_amounts_out.iter().any(|min| min < 0)
    {
        panic_with_error!(env, Error::InvalidSlippage);
    }

    let base_asset = read_base_asset(env);

    // The pool is caller-supplied, so what it returns is not trusted. Each leg's output is
    // the user's balance change in `tokens_out[i]`, read before and after the pool call.
    // That reading is only trustworthy for a Stellar Asset Contract, whose balances the
    // host keeps; buying the base asset itself is not a valid leg.
    for token_out in tokens_out.iter() {
        if token_out == base_asset
            || !matches!(token_out.executable(), Some(Executable::StellarAsset))
        {
            panic_with_error!(env, Error::InvalidToken);
        }
    }

    let mut results = Vec::new(env);
    let mut amounts_out = Vec::new(env);

    for (i, (comet_address_ref, token_out_ref)) in
        comet_addresses.iter().zip(tokens_out.iter()).enumerate()
    {
        let min_amount_out = min_amounts_out.map_or(0, |m| m.get_unchecked(i as u32));
        let token_out = token::Client::new(env, &token_out_ref);
        let balance_before = token_out.balance(user);

        // The pool's own `amount_out` is ignored; Comet also enforces `min_amount_out`.
        let (_, spot_price_after) = comet::Client::new(env, &comet_address_ref)
            .swap_exact_amount_in(
                &base_asset,
                &token_amount_in,
                &token_out_ref,
                &min_amount_out,
                &i128::MAX,
                user,
                fee_recipients,
            );

        // SAC balances are never negative, so this cannot overflow.
        let received = token_out.balance(user) - balance_before;
        if received < min_amount_out {
            panic_with_error!(env, Error::InvalidSlippage);
        }

        results.push_back((received, spot_price_after));
        amounts_out.push_back(received);
    }

    BatchSwapped {
        user: user.clone(),
        token_amount_in,
        comet_addresses: comet_addresses.clone(),
        amounts_out,
    }
    .publish(env);

    results
}

mod test;
