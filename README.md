# Smol Contracts

A Soroban smart contract for automated meme coin deployment and liquidity provision on the Stellar network.

## Overview

Smol Contracts is a Stellar Soroban contract that creates a token for each SMOL track and seeds a Comet AMM pool for it, so every new token has instant liquidity. The live factory is `CBRNUVLGFM5OYWAGZVGU7CTMP2UJLKZCLFY2ANUCK5UGKND6BBAA5PLA` on mainnet; its admin is the SMOL issuer, and its base asset is KALE.

### Key Features

- **Automated Token Deployment**: Creates Stellar Asset Contract (SAC) tokens from asset bytes
- **Instant Liquidity**: Deploys a Comet AMM pool for each new token
- **Batch Operations**: Creates multiple tokens in a single transaction
- **Batch Swaps**: Executes multiple swaps across different pools in one call
- **Admin Controls**: Upgradeable contract with configurable parameters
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
│   └── check-spec-parity.py # Compares the built contract spec against ext/smol_v1.wasm
├── rust-toolchain.toml      # Rust 1.100.0 + wasm32v1-none
├── Cargo.toml               # Workspace configuration
└── Makefile                 # Build automation
```

### Core Functions

#### `__constructor(admin, comet_wasm, base_asset)`
Initializes the contract with the admin address (the token issuer), the Comet Wasm hash, and the base asset (KALE) address.

#### `coin_it(user, asset_bytes, salt, fee_rule) -> (Address, Address)`
Creates a new meme coin and deploys its liquidity pool. Requires the user's and the admin's authorization.
- Deploys the SAC for `asset_bytes` (or reuses it if it already exists)
- Mints 10,000,000 tokens to the user
- Charges a 100 KALE mint fee, transferred from the user to the token's SAC admin (the issuer)
- Deploys a Comet pool (salted by `salt`, controller = issuer) seeded with 990,000,000 tokens and 100 KALE at 50/50 weights
- Returns `(token_address, pool_address)`

#### `coin_them(user, asset_bytes, salts, fee_rules) -> Vec<(Address, Address)>`
Batch version of `coin_it`. Results are returned in reverse input order, and the batch is truncated to the shortest of the three input vectors.

#### `swap_them_in(user, comet_addresses, tokens_out, token_amount_in, fee_recipients)`
Buys `token_amount_in` KALE worth of each token across the given Comet pools in a single transaction (no slippage limit; pairs are truncated to the shorter of the two vectors).

#### `update(new_admin, new_comet_wasm, new_base_asset)`
Updates contract configuration (admin only).

#### `upgrade(wasm_hash)`
Upgrades the contract to a new Wasm hash (admin only).

Configuration is stored in instance storage under the raw `Symbol` keys `admin`, `comet_wasm` and `base_asset`. Upgrades must keep these keys unchanged.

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
- `scripts/check-spec-parity.py` checks that the built contract spec matches the live factory (`ext/smol_v1.wasm`) entry for entry.
- The test suite includes a golden test that the pool and SAC addresses match `deriveMintPair` in `smol-workflow`, and an upgrade test that registers the live v1 Wasm, mints, upgrades to the freshly built Wasm, and checks that stored values and behavior are unchanged. That test reads `target/wasm32v1-none/release/smol.wasm` (override with `SMOL_WASM`), so build before running `cargo test`.

### Deployment

Uploading, deploying, and upgrading on mainnet are human-gated operations and are not part of the build. For a test deployment:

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
