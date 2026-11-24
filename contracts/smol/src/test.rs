#![cfg(test)]

extern crate std;

use std::rc::Rc;
use std::vec::Vec as StdVec;

use soroban_sdk::{
    Address, Bytes, BytesN, Env, Symbol, TryFromVal, TryIntoVal, Val, Vec,
    testutils::{Address as _, EnvTestConfig, Ledger as _},
    token, vec,
    xdr::{
        self, AccountId, AlphaNum4, AlphaNum12, Asset, AssetCode4, AssetCode12,
        ContractDataDurability, ContractIdPreimage, CreateContractArgs, HostFunction,
        LedgerEntryData, LedgerKey, LedgerKeyContractData, Limits, ScAddress, ScVal, WriteXdr,
    },
};

use crate::comet::{Client as CometClient, FeeRecipient, FeeRule, WASM as COMET_WASM};
use crate::{Contract, ContractArgs, ContractClient};

// ---------------------------------------------------------------------------
// Live mainnet constants (must match `smol-workflow/src/utils/chain.ts`).
// ---------------------------------------------------------------------------

const PUBLIC_PASSPHRASE: &str = "Public Global Stellar Network ; September 2015";
const SMOL_FACTORY: &str = "CBRNUVLGFM5OYWAGZVGU7CTMP2UJLKZCLFY2ANUCK5UGKND6BBAA5PLA";
const SMOL_ISSUER: &str = "GBVJZCVQIKK7SL2K6NL4BO6ZYNXAGNVBTAQDDNOIJ5VPP3IXCSE2SMOL";
const KALE_ISSUER: &str = "GBDVX4VELCDSQ54KQJYTNHXAHFLBCA77ZY2USQBM4CSHTTV7DME7KALE";
const KALE_SAC: &str = "CB23WRDQWGSP6YPMY4UV5C4OW5CBTXKYN3XEATG7KJEZCXMJBYEHOUOV";
const COMET_WASM_HASH: &str = "61e1fc5401a7b22418c2bd3bc5bd2c07241e4dae098c587c89f3f666aca12e37";
const SMOL_V1_WASM_HASH: &str = "1199117e0bd80b2a4863984c826c89326dff650381407f27ef5485d5f0468925";

/// Live SMOL factory Wasm (v1), fetched read-only from mainnet; see `scripts/verify-ext-wasm.sh`.
const SMOL_V1_WASM: &[u8] = include_bytes!("../../../ext/smol_v1.wasm");

/// Golden (track id, SAC, pool) vectors produced by `deriveMintPair` in
/// `smol-workflow/src/utils/chain.ts` (smol-workflow @ ac4307e) for five real track ids.
const GOLDEN: [(&str, &str, &str); 5] = [
    (
        "d99027bce64787f9964609dd28fd0117e057bb5ade1872528ddeecfa15627d56",
        "CC37SX5DY3HD7SVOMQRQRGLWPJM7EHVVVR2ZCQYIXTBOXKAGXHQPLDV7",
        "CAPEC32KA4PRXMQTYQNZ3CX3KIIRGFXEDUYT7JZACK6UWP4TIVHOQK6D",
    ),
    (
        "50de5db81840ed715b8f5753acabc934905e5ddc12d3eafec840d1c13c164e9d",
        "CA3ZNUAR3ETVMKFFBJ3ZSBJC7PSNFOB3I7DA7CK7E237E5YK4CH5XKRR",
        "CBRPXMU6KF66WEJCPO7LO6TLRQUO75SVOI25CGMSMWKZY5EX2IOFYSYW",
    ),
    (
        "5a7c5ac085f713533cef4b1f94e838a2f13e5df8a13965faf9480f462ebf8024",
        "CCY2C53DZWADHLDBL4OXJ5HEGL4JXW64RHSKP7ZM2VMNIOFG2N6HTVYV",
        "CBT7U53P4VW57VWAK4G6N4IMUWHRKVJIVVE7NOTUUAEQH4XRVXPUZLSK",
    ),
    (
        "35cf986b8435632481166973275eaf252f726fb742be8be7c41e5197bc8ccb68",
        "CDD6ZIM36IAHMITUOLORNZJQBBDHXEKSKDWKSCY2C4B5UJ5JUCWPRQHQ",
        "CAEWOWEJZ5DSWAOWUGHXJRY4HKYABRT4QNERFIYBHYYSB5FME2KUILOY",
    ),
    (
        "7b9b168a352621626bd9ac84f0bcd739f69d39d1c1c670748c9791e1451f5245",
        "CDD55WS6ILQKCD4ZEZA56CQWI63DITBCVZ5NI3GMBIQJON4RMHFO55CC",
        "CBOSY2ELOLYDOL4OR3QSSEW7KLS6SDMFYTMMC7X5YUEQNJBWHKWYLASM",
    ),
];

// Contract economics (unchanged from v1).
const COIN_AMOUNT: i128 = 10_000_000_0000000; // 10M minted to the creator
const POOL_COIN_AMOUNT: i128 = 990_000_000_0000000; // 990M seeded into the pool
const MINT_FEE: i128 = 100_0000000; // 100 KALE
const USER_KALE: i128 = 1_000_000_000_0000000;
/// Per-pool buy size in batch swaps; Comet rejects inputs above 1/3 of the pool balance.
const SWAP_IN: i128 = 25_0000000;

const STROOP: i128 = 10i128.pow(7);
const MAX_RATIO: i128 = (STROOP / 3) + 1;

// ---------------------------------------------------------------------------
// Test world: a mainnet-shaped ledger (public network id, SMOL issuer as admin,
// real KALE SAC as base asset, verified Comet Wasm uploaded).
// ---------------------------------------------------------------------------

struct World {
    env: Env,
    admin: Address,
    kale: Address,
    user: Address,
    comet_wasm: BytesN<32>,
}

impl World {
    fn new(capture_snapshot: bool) -> Self {
        let env = Env::new_with_config(EnvTestConfig {
            capture_snapshot_at_drop: capture_snapshot,
        });
        env.mock_all_auths();

        let network_id = env
            .crypto()
            .sha256(&Bytes::from_slice(&env, PUBLIC_PASSPHRASE.as_bytes()))
            .to_array();
        env.ledger().set_network_id(network_id);

        let admin = Address::from_str(&env, SMOL_ISSUER);
        let kale_issuer = Address::from_str(&env, KALE_ISSUER);
        create_account(&env, &admin);
        create_account(&env, &kale_issuer);

        let kale_asset = Asset::CreditAlphanum4(AlphaNum4 {
            asset_code: AssetCode4(*b"KALE"),
            issuer: account_id(&kale_issuer),
        });
        let kale: Address = env
            .host()
            .invoke_function(HostFunction::CreateContract(CreateContractArgs {
                contract_id_preimage: ContractIdPreimage::Asset(kale_asset),
                executable: xdr::ContractExecutable::StellarAsset,
            }))
            .unwrap()
            .try_into_val(&env)
            .unwrap();
        // Proves the public network id is in effect: the KALE SAC lands on its mainnet address.
        assert_eq!(kale, Address::from_str(&env, KALE_SAC));

        let kale_admin = token::StellarAssetClient::new(&env, &kale);
        // The SMOL issuer receives the mint fee, so it needs a KALE trustline (as on mainnet).
        kale_admin.trust(&admin);

        let user = Address::generate(&env);
        kale_admin.mint(&user, &USER_KALE);

        let comet_wasm = env.deployer().upload_contract_wasm(COMET_WASM);
        assert_eq!(comet_wasm.to_array(), hex32(COMET_WASM_HASH));

        World {
            env,
            admin,
            kale,
            user,
            comet_wasm,
        }
    }

    /// Register the CON-1 contract (native) at the live factory address.
    fn register_factory(&self) -> ContractClient<'_> {
        let factory = Address::from_str(&self.env, SMOL_FACTORY);
        self.env.register_at(
            &factory,
            Contract,
            ContractArgs::__constructor(&self.admin, &self.comet_wasm, &self.kale),
        );
        ContractClient::new(&self.env, &factory)
    }

    /// Register the live v1 factory Wasm at the live factory address, with the
    /// mainnet constructor arguments.
    fn register_factory_v1(&self) -> ContractClient<'_> {
        let factory = Address::from_str(&self.env, SMOL_FACTORY);
        self.env.register_at(
            &factory,
            SMOL_V1_WASM,
            ContractArgs::__constructor(&self.admin, &self.comet_wasm, &self.kale),
        );
        ContractClient::new(&self.env, &factory)
    }

    fn kale_balance(&self, id: &Address) -> i128 {
        token::Client::new(&self.env, &self.kale).balance(id)
    }

    fn track(&self, idx: usize) -> (Bytes, BytesN<32>, Address, Address) {
        let (id, sac, pool) = GOLDEN[idx];
        (
            track_asset_bytes(&self.env, id, &self.admin),
            BytesN::from_array(&self.env, &hex32(id)),
            Address::from_str(&self.env, sac),
            Address::from_str(&self.env, pool),
        )
    }
}

fn account_id(address: &Address) -> AccountId {
    match ScAddress::from(address) {
        ScAddress::Account(account_id) => account_id,
        other => panic!("not an account address: {other:?}"),
    }
}

fn create_account(env: &Env, address: &Address) {
    let account_id = account_id(address);
    let key = LedgerKey::Account(xdr::LedgerKeyAccount {
        account_id: account_id.clone(),
    });
    let entry = xdr::LedgerEntry {
        data: LedgerEntryData::Account(xdr::AccountEntry {
            account_id,
            balance: 0,
            flags: 0,
            home_domain: Default::default(),
            inflation_dest: None,
            num_sub_entries: 0,
            seq_num: xdr::SequenceNumber(0),
            thresholds: xdr::Thresholds([1; 4]),
            signers: Default::default(),
            ext: xdr::AccountEntryExt::V0,
        }),
        last_modified_ledger_seq: 0,
        ext: xdr::LedgerEntryExt::V0,
    };
    env.host()
        .add_ledger_entry(&Rc::new(key), &Rc::new(entry), None)
        .unwrap();
}

fn hex32(s: &str) -> [u8; 32] {
    assert_eq!(s.len(), 64);
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
    }
    out
}

/// Asset XDR for a track: `credit_alphanum12(code = first 12 hex chars of the id, issuer)`,
/// exactly as `deriveMintPair` builds `new Asset(id.slice(0, 12), SMOL_ISSUER)`.
fn track_asset_bytes(env: &Env, id: &str, issuer: &Address) -> Bytes {
    let mut code = [0u8; 12];
    code.copy_from_slice(&id.as_bytes()[..12]);
    asset12_bytes(env, AssetCode12(code), issuer)
}

fn asset12_bytes(env: &Env, code: AssetCode12, issuer: &Address) -> Bytes {
    let asset = Asset::CreditAlphanum12(AlphaNum12 {
        asset_code: code,
        issuer: account_id(issuer),
    });
    Bytes::from_slice(env, &asset.to_xdr(Limits::none()).unwrap())
}

fn counter_to_ascii(counter: u64) -> AssetCode12 {
    // Convert counter to 12-character ASCII bytes array (zero-padded)
    let mut code_bytes = [b'0'; 12];
    let mut pos = 11;
    let mut num = counter;

    while num > 0 {
        code_bytes[pos] = b'0' + (num % 10) as u8;
        num /= 10;
        pos = pos.saturating_sub(1);
    }

    AssetCode12(code_bytes)
}

fn ratio_floor(amount: i128) -> i128 {
    amount.checked_mul(MAX_RATIO).unwrap() / STROOP
}

/// Raw instance storage of a contract, as (key XDR, value XDR) pairs.
fn instance_storage(env: &Env, contract: &Address) -> StdVec<(StdVec<u8>, StdVec<u8>)> {
    let key = LedgerKey::ContractData(LedgerKeyContractData {
        contract: ScAddress::from(contract),
        key: ScVal::LedgerKeyContractInstance,
        durability: ContractDataDurability::Persistent,
    });
    let (entry, _) = env.host().get_ledger_entry(&Rc::new(key)).unwrap().unwrap();
    let LedgerEntryData::ContractData(data) = &entry.data else {
        panic!("not contract data");
    };
    let ScVal::ContractInstance(instance) = &data.val else {
        panic!("not a contract instance");
    };
    instance
        .storage
        .as_ref()
        .map(|map| {
            map.iter()
                .map(|e| {
                    (
                        e.key.to_xdr(Limits::none()).unwrap(),
                        e.val.to_xdr(Limits::none()).unwrap(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn executable_hash(contract: &Address) -> [u8; 32] {
    match contract.executable() {
        Some(soroban_sdk::Executable::Wasm(hash)) => hash.to_array(),
        other => panic!("unexpected executable for {contract:?}: {other:?}"),
    }
}

/// Path of the Wasm produced by `stellar contract build` (overridable with `SMOL_WASM`).
fn built_wasm() -> StdVec<u8> {
    let path = std::env::var("SMOL_WASM").unwrap_or_else(|_| {
        std::format!(
            "{}/../../target/wasm32v1-none/release/smol.wasm",
            env!("CARGO_MANIFEST_DIR")
        )
    });
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!("cannot read built Wasm at {path} ({e}); run `stellar contract build` first")
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn test() {
    let env = Env::default();
    let issuer = Address::from_str(&env, SMOL_ISSUER);

    assert_eq!(counter_to_ascii(0).0, *b"000000000000");
    assert_eq!(counter_to_ascii(1).0, *b"000000000001");
    assert_eq!(counter_to_ascii(1234567890).0, *b"001234567890");

    let asset_bytes = asset12_bytes(&env, counter_to_ascii(1), &issuer);
    // AssetType (4) + AssetCode12 (12) + PublicKeyType (4) + ed25519 key (32)
    assert_eq!(asset_bytes.len(), 52);

    let deployed = env
        .deployer()
        .with_stellar_asset(asset_bytes)
        .deployed_address();
    assert!(deployed.executable().is_none());
}

#[test]
fn test_mint() {
    let w = World::new(true);
    let env = &w.env;
    let client = w.register_factory();

    let asset_0 = asset12_bytes(env, counter_to_ascii(0), &w.admin);
    let asset_1 = asset12_bytes(env, counter_to_ascii(1), &w.admin);
    let expected_sac_0 = env
        .deployer()
        .with_stellar_asset(asset_0.clone())
        .deployed_address();

    let (token_0, pool_0) =
        client.coin_it(&w.user, &asset_0, &BytesN::from_array(env, &[1; 32]), &None);

    // SAC deployed at the deterministic asset address, with the issuer as admin.
    assert_eq!(token_0, expected_sac_0);
    assert!(token_0.exists());
    assert!(pool_0.exists());
    assert_eq!(
        token::StellarAssetClient::new(env, &token_0).admin(),
        w.admin
    );
    assert_eq!(executable_hash(&pool_0), hex32(COMET_WASM_HASH));

    // Creator receives 10M; pool holds 990M + the 100 KALE fee; fee passes through the admin.
    let token_0_client = token::Client::new(env, &token_0);
    assert_eq!(token_0_client.balance(&w.user), COIN_AMOUNT);
    assert_eq!(token_0_client.balance(&pool_0), POOL_COIN_AMOUNT);
    assert_eq!(w.kale_balance(&w.user), USER_KALE - MINT_FEE);
    assert_eq!(w.kale_balance(&pool_0), MINT_FEE);
    assert_eq!(w.kale_balance(&w.admin), 0);

    // Pool configuration matches the constructor arguments.
    let comet = CometClient::new(env, &pool_0);
    assert_eq!(comet.get_controller(), w.admin);
    assert_eq!(
        comet.get_tokens(),
        vec![env, token_0.clone(), w.kale.clone()]
    );
    assert_eq!(comet.get_balance(&token_0), POOL_COIN_AMOUNT);
    assert_eq!(comet.get_balance(&w.kale), MINT_FEE);
    assert_eq!(comet.get_fee_rule(), None);

    // A second coin gets a different SAC and pool, and a fee rule is passed through.
    let fee_rule = FeeRule {
        fee_asset: w.kale.clone(),
        recipients: vec![
            env,
            FeeRecipient {
                percent: 50_00000,
                recipient: w.admin.clone(),
            },
        ],
    };
    let (token_1, pool_1) = client.coin_it(
        &w.user,
        &asset_1,
        &BytesN::from_array(env, &[2; 32]),
        &Some(fee_rule.clone()),
    );
    assert_ne!(token_0, token_1);
    assert_ne!(pool_0, pool_1);
    assert_eq!(
        CometClient::new(env, &pool_1).get_fee_rule(),
        Some(fee_rule)
    );
    assert_eq!(w.kale_balance(&w.user), USER_KALE - 2 * MINT_FEE);

    // Re-coining an existing asset with a new salt re-uses the SAC (v1 behavior) and
    // deploys another pool.
    let (token_0b, pool_0b) =
        client.coin_it(&w.user, &asset_0, &BytesN::from_array(env, &[3; 32]), &None);
    assert_eq!(token_0b, token_0);
    assert_ne!(pool_0b, pool_0);
    assert_eq!(token_0_client.balance(&w.user), 2 * COIN_AMOUNT);

    // Buying through the pool: each purchase gets fewer tokens per KALE as the price rises.
    let mut first_out = 0;
    let (mut last_in, mut last_out): (i128, i128) = (0, 0);
    for i in 1..=100 {
        let amount_in = ratio_floor(comet.get_balance(&w.kale)).min(1250_0000000);
        let (amount_out, _) = comet.swap_exact_amount_in(
            &w.kale,
            &amount_in,
            &token_0,
            &0,
            &i128::MAX,
            &w.user,
            &None,
        );
        assert!(amount_out > 0);
        assert!(
            i == 1
                || amount_out.checked_mul(last_in).unwrap()
                    < last_out.checked_mul(amount_in).unwrap(),
            "swap {i}: rate did not decrease ({amount_out}/{amount_in} vs {last_out}/{last_in})"
        );
        (last_in, last_out) = (amount_in, amount_out);
        if i == 1 {
            first_out = amount_out;
        }
    }
    assert!(comet.get_balance(&token_0) < POOL_COIN_AMOUNT);

    // Selling back the first purchase returns some KALE but less than the pool holds.
    let pool_kale = comet.get_balance(&w.kale);
    let (kale_out, _) = comet.swap_exact_amount_in(
        &token_0,
        &first_out,
        &w.kale,
        &0,
        &i128::MAX,
        &w.user,
        &None,
    );
    assert!(kale_out > 0 && kale_out < pool_kale);
}

#[test]
fn test_golden_pool_addresses() {
    let w = World::new(false);
    let client = w.register_factory();

    for (idx, (id, _, _)) in GOLDEN.iter().enumerate() {
        let (asset_bytes, salt, sac, pool) = w.track(idx);
        let (got_sac, got_pool) = client.coin_it(&w.user, &asset_bytes, &salt, &None);
        assert_eq!(got_sac, sac, "SAC mismatch for {id}");
        assert_eq!(got_pool, pool, "pool mismatch for {id}");
    }
}

#[test]
fn test_coin_them_order_and_truncation() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();

    let (a0, s0, sac0, pool0) = w.track(0);
    let (a1, s1, sac1, pool1) = w.track(1);
    let (a2, s2, _, _) = w.track(2);

    // Results come back in reverse input order (push_front), and the shortest input
    // (fee_rules, length 2) truncates the batch: the third asset is not coined.
    let results = client.coin_them(
        &w.user,
        &vec![env, a0, a1, a2.clone()],
        &vec![env, s0, s1, s2],
        &vec![env, None, None],
    );
    assert_eq!(results, vec![env, (sac1, pool1), (sac0, pool0)]);
    assert!(
        env.deployer()
            .with_stellar_asset(a2)
            .deployed_address()
            .executable()
            .is_none()
    );
    assert_eq!(w.kale_balance(&w.user), USER_KALE - 2 * MINT_FEE);
}

#[test]
fn test_swap_them_in_truncation() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();

    let (a0, s0, sac0, pool0) = w.track(0);
    let (a1, s1, sac1, pool1) = w.track(1);
    client.coin_them(
        &w.user,
        &vec![env, a0, a1],
        &vec![env, s0, s1],
        &vec![env, None, None],
    );

    let buyer = Address::generate(env);
    token::StellarAssetClient::new(env, &w.kale).mint(&buyer, &(10 * MINT_FEE));

    // Three pools but only two tokens_out: only the first two pairs swap.
    client.swap_them_in(
        &buyer,
        &vec![env, pool0.clone(), pool1.clone(), pool0.clone()],
        &vec![env, sac0.clone(), sac1.clone()],
        &SWAP_IN,
        &None,
    );
    assert_eq!(w.kale_balance(&buyer), 10 * MINT_FEE - 2 * SWAP_IN);
    assert!(token::Client::new(env, &sac0).balance(&buyer) > 0);
    assert!(token::Client::new(env, &sac1).balance(&buyer) > 0);
    assert_eq!(w.kale_balance(&pool0), MINT_FEE + SWAP_IN);
    assert_eq!(w.kale_balance(&pool1), MINT_FEE + SWAP_IN);
}

#[test]
fn test_update_and_upgrade_require_admin() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();

    // Without mocked auths, the admin signature is required.
    env.set_auths(&[]);
    assert!(client.try_update(&None, &None, &None).is_err());
    assert!(client.try_upgrade(&w.comet_wasm).is_err());

    // With the admin's auth, update rotates each value independently.
    env.mock_all_auths();
    let new_admin = Address::generate(env);
    client.update(&Some(new_admin.clone()), &None, &None);
    assert_eq!(
        env.auths()[0].0,
        w.admin,
        "update must be authorized by the previous admin"
    );
    let factory = client.address.clone();
    env.as_contract(&factory, || {
        let storage = env.storage().instance();
        let admin: Address = storage.get(&Symbol::new(env, "admin")).unwrap();
        let comet: BytesN<32> = storage.get(&Symbol::new(env, "comet_wasm")).unwrap();
        let base: Address = storage.get(&Symbol::new(env, "base_asset")).unwrap();
        assert_eq!(admin, new_admin);
        assert_eq!(comet, w.comet_wasm);
        assert_eq!(base, w.kale);
    });
}

/// Populated upgrade: live v1 Wasm with mainnet constructor arguments mints, is upgraded
/// to the CON-1 build, and must then behave exactly like a v1 instance that was never
/// upgraded (same stored keys/values, same coin_it/coin_them/swap_them_in results and
/// balances).
#[test]
fn test_v1_upgrade_populated() {
    let new_wasm = built_wasm();

    let v1 = World::new(false);
    let up = World::new(false);
    let v1_client = v1.register_factory_v1();
    let up_client = up.register_factory_v1();
    let factory = up_client.address.clone();

    assert_eq!(executable_hash(&factory), hex32(SMOL_V1_WASM_HASH));

    // Pre-upgrade activity on both instances.
    for (w, c) in [(&v1, &v1_client), (&up, &up_client)] {
        let (a, s, sac, pool) = w.track(0);
        assert_eq!(c.coin_it(&w.user, &a, &s, &None), (sac, pool));
    }

    // Stored instance values use raw Symbol keys and hold the constructor values.
    let before = instance_storage(&up.env, &factory);
    assert_eq!(before, instance_storage(&v1.env, &factory));
    let expected: StdVec<(StdVec<u8>, StdVec<u8>)> = {
        let env = &up.env;
        let mut kv: StdVec<(ScVal, ScVal)> = [
            ("admin", up.admin.to_val()),
            ("base_asset", up.kale.to_val()),
            ("comet_wasm", up.comet_wasm.to_val()),
        ]
        .into_iter()
        .map(|(k, v): (&str, Val)| {
            let k: ScVal = Symbol::new(env, k).to_val().try_into_val(env).unwrap();
            let v: ScVal = v.try_into_val(env).unwrap();
            (k, v)
        })
        .collect();
        kv.sort_by(|a, b| a.0.cmp(&b.0));
        kv.into_iter()
            .map(|(k, v)| {
                (
                    k.to_xdr(Limits::none()).unwrap(),
                    v.to_xdr(Limits::none()).unwrap(),
                )
            })
            .collect()
    };
    assert_eq!(before, expected);

    // Upgrade to the CON-1 build (admin-authorized).
    let new_hash = up.env.deployer().upload_contract_wasm(new_wasm.as_slice());
    up_client.upgrade(&new_hash);
    assert_eq!(up.env.auths()[0].0, up.admin);
    assert_eq!(executable_hash(&factory), new_hash.to_array());
    assert_ne!(new_hash.to_array(), hex32(SMOL_V1_WASM_HASH));

    // Stored keys and values are byte-identical after the upgrade.
    assert_eq!(instance_storage(&up.env, &factory), before);

    // coin_it / coin_them / swap_them_in behave identically to the un-upgraded v1.
    let mut outputs = StdVec::new();
    for (w, c) in [(&v1, &v1_client), (&up, &up_client)] {
        let env = &w.env;
        let (a1, s1, sac1, pool1) = w.track(1);
        assert_eq!(
            c.coin_it(&w.user, &a1, &s1, &None),
            (sac1.clone(), pool1.clone())
        );

        let (a2, s2, sac2, pool2) = w.track(2);
        let (a3, s3, sac3, pool3) = w.track(3);
        let (a4, s4, sac4, pool4) = w.track(4);
        let batch = c.coin_them(
            &w.user,
            &vec![env, a2, a3, a4],
            &vec![env, s2, s3, s4],
            &vec![env, None, None, None],
        );
        assert_eq!(
            batch,
            vec![
                env,
                (sac4.clone(), pool4.clone()),
                (sac3.clone(), pool3.clone()),
                (sac2.clone(), pool2.clone())
            ]
        );

        c.swap_them_in(
            &w.user,
            &vec![env, pool1.clone(), pool4.clone()],
            &vec![env, sac1.clone(), sac4.clone()],
            &SWAP_IN,
            &None,
        );

        let balances: StdVec<i128> = [
            w.kale_balance(&w.user),
            w.kale_balance(&w.admin),
            w.kale_balance(&pool1),
            w.kale_balance(&pool4),
            token::Client::new(env, &sac1).balance(&w.user),
            token::Client::new(env, &sac4).balance(&w.user),
            token::Client::new(env, &sac1).balance(&pool1),
            token::Client::new(env, &sac4).balance(&pool4),
        ]
        .into();
        outputs.push((batch, balances));
    }
    // Compare the results across the two environments by their XDR encoding.
    let encode = |env: &Env, batch: &Vec<(Address, Address)>| -> StdVec<u8> {
        let v = ScVal::try_from_val(env, &batch.to_val()).unwrap();
        v.to_xdr(Limits::none()).unwrap()
    };
    assert_eq!(
        encode(&v1.env, &outputs[0].0),
        encode(&up.env, &outputs[1].0)
    );
    assert_eq!(outputs[0].1, outputs[1].1);
    assert_eq!(outputs[1].1[0], USER_KALE - 5 * MINT_FEE - 2 * SWAP_IN);

    // Stored values are still untouched after post-upgrade activity.
    assert_eq!(instance_storage(&up.env, &factory), before);
}
