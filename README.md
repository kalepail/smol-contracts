# Smol Contracts

Soroban smart contracts behind [SMOL](https://smol.xyz) — an AI music platform on Stellar — for automated song-token deployment and Comet AMM liquidity provision.

## Overview

Smol Contracts is a Stellar Soroban contract that creates a token for each public [SMOL](https://smol.xyz/about) AI song track and seeds a Comet AMM pool for it, so every new song token has instant liquidity. The live factory is `CBRNUVLGFM5OYWAGZVGU7CTMP2UJLKZCLFY2ANUCK5UGKND6BBAA5PLA` on mainnet; its admin is the SMOL issuer, and its base asset is KALE.

### Key Features

- **Automated Token Deployment**: Creates Stellar Asset Contract (SAC) tokens from asset bytes
- **Instant Liquidity**: Deploys a Comet AMM pool for each new token
- **Batch Operations**: Creates multiple tokens in a single transaction
- **Batch Swaps**: Executes multiple swaps across different pools in one call
- **Admin Controls**: Upgradeable contract with configurable parameters, and an optional two-step `owner` role that takes upgrade authority away from the hot minting key
- **One Mint per Token**: The factory refuses to mint the same SAC twice
- **Fee Structure**: 100 KALE mint fee per token

## Architecture

### Contract Structure

```
.
├── contracts/
│   └── smol/
│       ├── src/
│       │   ├── lib.rs        # Contract implementation (Comet interface via contractimport!)
│       │   └── test.rs       # Test suite
│       └── Cargo.toml
├── ext/
│   ├── comet.wasm           # Live Comet AMM pool Wasm (SHA-256 61e1fc54…)
│   └── smol_v1.wasm         # Live SMOL factory Wasm (SHA-256 1199117e…), for upgrade tests
├── scripts/
│   ├── verify-ext-wasm.sh   # Checks the SHA-256 of both ext/*.wasm files
│   └── check-spec-parity.py # Compares the built contract spec against ext/smol_v1.wasm (--superset for additive changes)
├── rust-toolchain.toml      # Rust 1.100.0 + wasm32v1-none
├── Cargo.toml               # Workspace configuration
└── Makefile                 # Build automation
```

### Core Functions

The six v1 entrypoints keep their exact signatures (spec entries byte-identical to the live Wasm). Since CON-2 they validate their inputs and fail with typed errors where v1 silently truncated or re-minted; see [Errors](#errors).

#### `__constructor(admin, comet_wasm, base_asset)`
Initializes the contract with the admin address (the token issuer), the Comet Wasm hash, and the base asset (KALE) address.

#### `coin_it(user, asset_bytes, salt, fee_rule) -> (Address, Address)`
Creates a new meme coin and deploys its liquidity pool. Requires the user's and the admin's authorization.
- Fails with `AlreadyCoined` if this factory already minted the SAC for `asset_bytes` (any salt, any user)
- Deploys the SAC for `asset_bytes`, or uses it if someone already deployed it (deploying a SAC is permissionless, so an existing but unminted SAC does not block the mint)
- Fails with `SacAdminMismatch` unless the SAC administrator is the factory `admin`
- Mints 10,000,000 tokens to the user
- Charges a 100 KALE mint fee, transferred from the user to the SAC administrator (the issuer)
- Deploys a Comet pool (salted by `salt`, controller = issuer) seeded with 990,000,000 tokens and 100 KALE at 50/50 weights
- Records the mint marker and emits `Coined`
- Returns `(token_address, pool_address)`

#### `coin_them(user, asset_bytes, salts, fee_rules) -> Vec<(Address, Address)>`
Batch version of `coin_it`. Results are returned in **reverse** input order (v1 behavior, kept for existing callers). The three vectors must be non-empty (`EmptyBatch`) and of equal length (`InvalidVectorLen`); v1 truncated to the shortest. If any item fails, the whole batch fails and nothing is minted or marked.

#### `coin_batch(user, asset_bytes, salts, fee_rules) -> Vec<(Address, Address)>` (new)
Same as `coin_them`, but returns results in **input** order.

#### `swap_them_in(user, comet_addresses, tokens_out, token_amount_in, fee_recipients)`
Buys `token_amount_in` KALE worth of each token across the given Comet pools in a single transaction, with **no slippage limit**. The vectors must be non-empty and of equal length, `token_amount_in` must be positive (`InvalidAmount`), and every `tokens_out` entry must be a Stellar Asset Contract other than the base asset (`InvalidToken`). The SAC-only output restriction is new in CON-2 and applies to this legacy entrypoint too: a call that v1 accepted with a non-SAC output token now fails. Emits `BatchSwapped` with the measured amounts (see below).

#### `swap_them_in_v2(user, comet_addresses, tokens_out, token_amount_in, min_amounts_out, fee_recipients) -> Vec<(i128, i128)>` (new)
Like `swap_them_in`, with a minimum output per leg. Negative minimums fail with `InvalidSlippage`; a minimum of 0 means no limit for that leg. Returns each leg's `(amount_out, spot_price_after)` in input order.

The pool addresses are supplied by the caller, so the factory never trusts what a pool returns:
- Each `tokens_out[i]` must be a Stellar Asset Contract (its balances are kept by the host, so no contract can misreport them) and must not be the base asset. Otherwise the call fails with `InvalidToken` before any pool is called.
- `amount_out` is the user's balance of `tokens_out[i]` right after the pool call minus the balance right before it. The pool's own reported amount is ignored. A pool that delivers less than it claims, nothing, or a different token is measured as delivering what actually arrived.
- `min_amounts_out[i]` is passed to the pool (Comet enforces it first and fails with its own `ErrLimitOut` = 20) and enforced again by the factory on the measured amount (`InvalidSlippage`). Any failing leg fails the whole call.
- The returned `amount_out` and `BatchSwapped.amounts_out` are those measured amounts. They never exceed what the user received. `spot_price_after` is passed through from the pool unverified; treat it as informational.
- The guarantee holds at the end of each leg: each leg is measured across its own pool call only, and the factory never requests a transfer of an output token. It does not cover the user's balance after later legs or at the end of the transaction. A later pool call can still reduce an earlier leg's tokens without a fresh signature from the user, for example by spending an allowance the user already granted for that token, or through an authorized clawback when the holding is clawback-enabled.

#### `update(new_admin, new_comet_wasm, new_base_asset)`
Updates contract configuration. Requires the owner, or the admin while no owner is set. `new_admin` must not be the owner or the pending owner (`Unauthorized`). Emits `ConfigUpdated` with the resulting values, including `pending_owner`.

#### `upgrade(wasm_hash)`
Upgrades the contract to a new Wasm hash. Requires the owner, or the admin while no owner is set. Rolling back to the live v1 Wasm (`1199117e…`) also requires the admin's signature and removes any open ownership proposal, whether or not an owner is set; see [Rollback to v1](#rollback-to-v1). Fails with `Unauthorized` while one key holds both roles. Emits `Upgraded`.

#### `propose_owner(new_owner)` / `accept_owner()` (new)
Two-step transfer of the owner role. `propose_owner` requires the owner (or the admin while no owner is set) and records `new_owner` as pending; `accept_owner` requires the pending owner's authorization, makes it the owner and clears the proposal. To withdraw a proposal, propose a different address (for example the current owner).

#### `get_config() -> Config` (new)
Read-only view of `admin`, `owner`, `pending_owner`, `comet_wasm` and `base_asset`.

### Roles

- **`admin`**: the SMOL issuer and hot co-signer of every mint (`coin_it`, `coin_them`, `coin_batch`). It must stay the issuer of the minted assets: `coin_*` fails with `SacAdminMismatch` when the SAC administrator is a different address, so rotating `admin` to a new key only works for assets issued by that key.
- **`owner`**: gates `update`, `upgrade` and `propose_owner`. While no owner is set these fall back to `admin`, which is the v1 behavior. Once an owner is set it is never unset, and the admin can no longer call them.
- **Rotating the admin pins the owner.** If `update` changes `admin` while no owner is set, the owner is first set to the current (authorizing) admin. Rotating the hot minting key therefore never hands upgrade authority to the new hot key.
- **The admin never holds the owner or the pending owner role.** CON-2 keeps `owner != admin` and `pending_owner != admin`:
  - `propose_owner(admin)` fails with `Unauthorized`;
  - `update` making the owner or the pending owner the admin fails with `Unauthorized`;
  - `accept_owner` fails with `Unauthorized` while the pending owner is the admin.

  A pending owner therefore can never serve as the admin while its proposal is open, so retiring a (possibly compromised) hot key can never leave that key an ownership proposal to accept later. A proposal for a cold key is kept when an unrelated admin rotation happens; it is never dropped silently.
- **Only v1 code can break those invariants**, by rotating `admin` while the contract is rolled back. Rolling back to v1 removes any open proposal first, so v1 can only leave the admin equal to the owner. After re-upgrading, CON-2 handles the result:
  - **`admin == owner`**: `upgrade`, and any `update` that leaves the admin equal to the owner, fail with `Unauthorized`. Mints and swaps are not role-gated and keep working. Recovery, signed by that key, is either `update(Some(<new admin>), …)` to move the admin away, or `propose_owner(<new cold owner>)` followed by its `accept_owner` when the admin has to stay the issuer. Neither path is blocked, so the contract cannot be locked out.
  - **`admin == pending_owner`** cannot result from a v1 rollback. As defense in depth against any other code that rotates the admin, `accept_owner` fails with `Unauthorized` in that state, and the next `update` that rotates the admin away also removes that proposal (`ConfigUpdated.pending_owner` shows it). A new `propose_owner` replaces it too.
- **To retire a compromised admin while no owner is set**, first move the owner role to a cold key (`propose_owner`, `accept_owner`), then rotate. A rotation without an owner pins the outgoing admin as owner.

Recommended order for a live upgrade: upgrade (admin signs), then immediately `propose_owner(<cold or multisig owner>)` (admin signs) and `accept_owner` (owner signs). Until `accept_owner`, the hot admin keeps upgrade authority.

### Rollback to v1

The live v1 Wasm (`1199117e…`) reads the same instance storage. It ignores `owner` and the mint markers, and it gives **sole** upgrade and configuration authority to the stored `admin`.

**Rolling back to v1 clears any pending ownership proposal.** v1 cannot see or guard `pending_owner`: a nominee could otherwise serve as the v1 admin, be retired there, and accept its old proposal after the re-upgrade. `upgrade(1199117e…)` therefore removes `pending_owner` in the same transaction, whether or not an owner is set. It leaves every other key unchanged and emits only `Upgraded`, so an indexer that tracks `OwnerProposed` should treat an `Upgraded` event for the v1 hash as withdrawing any open proposal. After re-upgrading to CON-2 there is no proposal to accept: the owner (or the admin while no owner is set) must call `propose_owner` again.

Rolling back and re-upgrading has two operational preconditions:

1. **Before rolling back, prove signer control of the stored admin.** After the rollback only that key can upgrade or configure the contract; if it is lost, the contract cannot be recovered. CON-2 enforces this for the v1 hash: `upgrade(1199117e…)` needs the owner's **and** the admin's signatures, so the rollback transaction is itself the proof. Read `get_config().admin` first, and if that key is unusable or compromised, rotate it with `update` before rolling back. Any other admin-governed target must be checked the same way by hand.
2. **Before re-upgrading to CON-2, make sure the stored admin is not the retained owner, and that you still control the retained owner.** While rolled back, the v1 admin can rotate itself to any address. `get_config` needs CON-2 code, so read the raw `admin` and `owner` keys from the contract's instance ledger entry instead (for example with an RPC `getLedgerEntries` call on the instance key); `pending_owner` should be absent. If the admin equals the retained owner, rotate it on v1 first. Otherwise CON-2 comes back with the roles collided: `upgrade` and configuration `update`s stay blocked until the roles are separated (see [Roles](#roles)). The retained owner regains sole upgrade authority after the re-upgrade, so if that key has been lost, do not re-upgrade to CON-2. Then propose any new owner afresh.

Markers stay in storage while rolled back and take effect again after re-upgrading. CON-2 extends only its own code TTL, so the v1 Wasm must be kept live separately if it is the rollback target.

### Storage

Instance storage uses raw `Symbol` keys, exactly as the live v1 factory wrote them, so an in-place upgrade reads the existing state. Never replace them with a `#[contracttype]` enum key, which encodes differently.

| Key | Type | Since |
|---|---|---|
| `admin` | `Address` | v1 |
| `comet_wasm` | `BytesN<32>` | v1 |
| `base_asset` | `Address` | v1 |
| `owner` | `Address` | CON-2, absent until set |
| `pending_owner` | `Address` | CON-2, absent unless a proposal is open |

Persistent storage holds one mint marker per minted SAC: key `("coined", sac_address)` (an `ScVec` of `Symbol` and `Address`), value `true`.

### Mint marker coverage

- The marker is keyed by the SAC address derived from `asset_bytes`, so every encoding of the same asset maps to one marker. It is never inferred from the SAC existing.
- **SACs minted before the CON-2 upgrade have no marker.** The contract cannot tell them apart from unminted assets, so it would mint them again. Until they are backfilled, the off-chain guard in `smol-workflow` (WF-0) is what prevents a second mint of a historical track.
- Markers are written with the maximum TTL and are not extended afterwards. An archived marker is still the same ledger key: a transaction touching it must restore it first (automatic restore in protocol 23+ when the restore is included in the transaction), and otherwise fails. It never reads as "not coined".
- Rolling back to the v1 Wasm ignores markers (v1 re-mints an existing SAC). Markers stay in storage and take effect again after re-upgrading. See [Rollback to v1](#rollback-to-v1).

### Errors

| Code | Name | Raised when |
|---|---|---|
| 1 | `NotInitialized` | `admin`, `comet_wasm` or `base_asset` is missing |
| 2 | `Unauthorized` | a call would make one key both admin and owner, or both admin and pending owner; or, after a v1 rollback left one key as both admin and owner, a call that does not separate them |
| 3 | `InvalidVectorLen` | batch vectors differ in length |
| 4 | `EmptyBatch` | batch vectors are empty |
| 5 | `InvalidAmount` | `token_amount_in <= 0` in a swap |
| 6 | `SacAdminMismatch` | the SAC administrator is not `admin` |
| 7 | `AlreadyCoined` | the SAC already has a mint marker |
| 8 | `NoPendingOwner` | `accept_owner` with no open proposal |
| 9 | `InvalidSlippage` | a negative minimum, or a leg delivered less than its minimum (measured on the user's balance) |
| 10 | `InvalidToken` | a `tokens_out` entry is the base asset or not a Stellar Asset Contract |

Missing authorization is a host error, not one of these. Errors raised by a Comet pool (for example `ErrLimitOut` = 20) pass through unchanged; their numbers overlap with these, so read them together with the entrypoint and the diagnostic events.

### Events

| Event | Topics | Data |
|---|---|---|
| `ConfigUpdated` | `config_updated` | `admin`, `owner` and `pending_owner` (each omitted when unset), `comet_wasm`, `base_asset` |
| `OwnerProposed` | `owner_proposed`, `pending_owner` | `proposed_by` |
| `OwnerAccepted` | `owner_accepted`, `owner` | `previous_owner` (omitted when none) |
| `Upgraded` | `upgraded` | `wasm_hash` |
| `Coined` | `coined`, `sac`, `user` | `pool` |
| `BatchSwapped` | `batch_swapped`, `user` | `token_amount_in`, `comet_addresses`, `amounts_out` (measured balance increases, not pool-reported amounts) |

The upgrade from v1 runs v1 code, so it emits no `Upgraded` event.

### TTL

Every state-changing entrypoint extends the contract instance and its own code with `extend_ttl(max - 30 days, max)`, where `max` is the network's maximum TTL (3,110,399 ledgers on mainnet today). The extension happens at most once per 30 days of TTL used, so most calls pay no extra rent. It does not extend the Comet pool code, other Wasm (such as the v1 rollback target), or mint markers. Those need their own extension.

## Usage

### Prerequisites

- [Stellar CLI](https://developers.stellar.org/docs/tools/developer-tools/cli) 30.0.0 or later (required by `soroban-sdk` 30)
- Rust via `rustup`; `rust-toolchain.toml` pins Rust 1.100.0 with the `wasm32v1-none` target
- Make (optional, for convenience commands)

### Building

```bash
make build
# or
stellar contract build
```

`stellar contract build` writes an optimized Wasm to `target/wasm32v1-none/release/smol.wasm`; no separate optimize step is needed.

### Testing and verification

```bash
make test         # builds, then cargo test --locked
make check        # fmt + clippy, ext Wasm hashes, tests, spec parity
```

- `scripts/verify-ext-wasm.sh` checks `ext/comet.wasm` and `ext/smol_v1.wasm` against the live mainnet hashes.
- `scripts/check-spec-parity.py --superset` checks that every spec entry of the live factory (`ext/smol_v1.wasm`) is byte-identical in the built contract and lists the added entries. Without `--superset` it requires an exact match.
- The test suite includes a golden test that the pool and SAC addresses match `deriveMintPair` in `smol-workflow`, upgrade tests that register the live v1 Wasm, mint, upgrade to the freshly built Wasm, and check stored values, behavior, the owner hand-off and a rollback to v1. A resource test checks that the largest frontend batches (5 coins, 9 swaps) stay within mainnet limits. These tests read `target/wasm32v1-none/release/smol.wasm` (override with `SMOL_WASM`), so build before running `cargo test`.

### Deployment

Follow the [mainnet upgrade and rollback runbook](docs/MAINNET_UPGRADE_RUNBOOK.md) for the human-operated mainnet change.

On `v*` tag pushes, the workflow publishes the `smol-wasm` Actions artifact with embedded source metadata, `SHA256SUMS`, and GitHub build provenance. Rebuild from the tag with Stellar CLI 30.0.1 and `stellar contract build --locked --meta "source_repo=github:kalepail/smol-contracts"` and compare the Wasm digest with `SHA256SUMS`. Verify the downloaded artifact with `gh attestation verify smol.wasm --repo kalepail/smol-contracts`. [SEP-55](https://github.com/stellar/stellar-protocol/blob/master/ecosystem/sep-0055.md)

For a test deployment:

1. Upload the contract Wasm:
```bash
stellar contract upload \
  --wasm target/wasm32v1-none/release/smol.wasm \
  --network testnet \
  --source default
```

2. Deploy the contract:
```bash
stellar contract deploy \
  --wasm target/wasm32v1-none/release/smol.wasm \
  --network testnet \
  --source default \
  -- \
  --admin <ADMIN_ADDRESS> \
  --comet_wasm <COMET_WASM_HASH> \
  --base_asset <BASE_ASSET_ADDRESS>
```

### Generating TypeScript Bindings

```bash
stellar contract bindings typescript \
  --wasm target/wasm32v1-none/release/smol.wasm \
  --output-dir bindings/smol-sdk \
  --overwrite
```

## Token Economics

Each token created through Smol has the following characteristics:

- **Total Supply**: 1,000,000,000 tokens
  - 10,000,000 (1%) minted to the creator
  - 990,000,000 (99%) seeded into the Comet pool
- **Mint Fee**: 100 KALE, paid by the creator to the issuer and then seeded into the pool alongside the tokens
- **Pool**: 50/50 weights, 990,000,000 tokens and 100 KALE at creation
- **Swap Fees**:
  - Dynamic fees between 5% and 95%
  - Based on the pool's KALE balance, between 100 KALE (low utilization) and 70,000 KALE (high utilization)
  - Optional custom fee rule per pool
