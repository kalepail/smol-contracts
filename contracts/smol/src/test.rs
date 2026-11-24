#![cfg(test)]

extern crate std;

use core::fmt::Debug;
use std::rc::Rc;
use std::vec::Vec as StdVec;

use soroban_sdk::{
    Address, Bytes, BytesN, Env, Error as SdkError, Event as _, IntoVal, InvokeError, Symbol,
    TryFromVal, TryIntoVal, Val, Vec,
    testutils::{
        Address as _, AuthorizedFunction, Deployer as _, EnvTestConfig, Events as _, Ledger as _,
        MockAuth, MockAuthInvoke,
        cost_estimate::{
            InvocationResourceLimits, InvocationResources, NetworkInvocationResourceLimits,
        },
        storage::Persistent as _,
    },
    token, vec,
    xdr::{
        self, AccountId, AlphaNum4, AlphaNum12, Asset, AssetCode4, AssetCode12,
        ContractDataDurability, ContractIdPreimage, CreateContractArgs, HostFunction,
        InvokeContractArgs, LedgerEntryData, LedgerKey, LedgerKeyContractCode,
        LedgerKeyContractData, Limits, ScAddress, ScError, ScErrorCode, ScErrorType, ScString,
        ScSymbol, ScVal, ScVec, SorobanAuthorizationEntry, SorobanAuthorizedFunction,
        SorobanAuthorizedInvocation, SorobanCredentials, WriteXdr,
    },
};

use crate::comet::{Client as CometClient, FeeRecipient, FeeRule, WASM as COMET_WASM};
use crate::{
    BatchSwapped, Coined, Config, ConfigUpdated, Contract, ContractArgs, ContractClient, Error,
    OwnerAccepted, OwnerProposed, Upgraded,
};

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

// Mainnet network settings (read from the public RPC for the CON-1 review) and a recent
// mainnet ledger, so TTL arithmetic in the tests matches production.
const MAINNET_MAX_ENTRY_TTL: u32 = 3_110_400;
const MAINNET_MIN_PERSISTENT_TTL: u32 = 2_073_600;
const START_LEDGER: u32 = 65_648_783;
const DAY_IN_LEDGERS: u32 = 17_280;
/// Must match `TTL_BUMP_WINDOW` in `lib.rs`.
const TTL_BUMP_WINDOW: u32 = 30 * DAY_IN_LEDGERS;
/// The highest TTL an entry can have on this ledger (`max_entry_ttl - 1`).
const MAX_TTL: u32 = MAINNET_MAX_ENTRY_TTL - 1;

/// Comet's `ErrLimitOut` contract error (`ext/comet.wasm` spec).
const COMET_ERR_LIMIT_OUT: u32 = 20;

// ---------------------------------------------------------------------------
// Test world: a mainnet-shaped ledger (public network id, mainnet TTL settings, SMOL
// issuer as admin, real KALE SAC as base asset, verified Comet Wasm uploaded).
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
        env.ledger().with_mut(|li| {
            li.sequence_number = START_LEDGER;
            li.max_entry_ttl = MAINNET_MAX_ENTRY_TTL;
            li.min_persistent_entry_ttl = MAINNET_MIN_PERSISTENT_TTL;
        });

        let network_id = env
            .crypto()
            .sha256(&Bytes::from_slice(&env, PUBLIC_PASSPHRASE.as_bytes()))
            .to_array();
        env.ledger().set_network_id(network_id);

        let admin = Address::from_str(&env, SMOL_ISSUER);
        let kale_issuer = Address::from_str(&env, KALE_ISSUER);
        create_account(&env, &admin);
        create_account(&env, &kale_issuer);

        let kale = deploy_sac(
            &env,
            Asset::CreditAlphanum4(AlphaNum4 {
                asset_code: AssetCode4(*b"KALE"),
                issuer: account_id(&kale_issuer),
            }),
        );
        // Proves the public network id is in effect: the KALE SAC lands on its mainnet address.
        assert_eq!(kale, Address::from_str(&env, KALE_SAC));

        let kale_admin = token::StellarAssetClient::new(&env, &kale);
        // The SMOL issuer receives the mint fee, so it needs a KALE trustline (as on mainnet).
        kale_admin.trust(&admin);

        let user = Address::generate(&env);
        kale_admin.mint(&user, &USER_KALE);

        let comet_wasm = env.deployer().upload_contract_wasm(COMET_WASM);
        assert_eq!(comet_wasm.to_array(), hex32(COMET_WASM_HASH));

        // The test host's own budget (100M CPU / 40 MB) is cumulative over the whole Env,
        // setup included. Lift it; every invocation is still checked against the mainnet
        // per-invocation limits, which the SDK enforces by default.
        env.cost_estimate().budget().reset_unlimited();

        World {
            env,
            admin,
            kale,
            user,
            comet_wasm,
        }
    }

    /// Register the CON-2 contract (native) at the live factory address.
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
        self.register_factory_from(SMOL_V1_WASM)
    }

    /// Register the built CON-2 Wasm at the live factory address. Used where the exact
    /// host error matters: a failed `require_auth` in a native test contract surfaces as
    /// `Error(Context, InvalidAction)`, while the Wasm reports `Error(Auth, InvalidAction)`
    /// as on chain.
    fn register_factory_wasm(&self) -> ContractClient<'_> {
        self.register_factory_from(&built_wasm())
    }

    /// The live v1 factory, upgraded by its admin to the built CON-2 Wasm. Returns the
    /// client, the CON-2 Wasm hash and the v1 Wasm hash (the rollback target).
    fn con2_over_v1(&self) -> (ContractClient<'_>, BytesN<32>, BytesN<32>) {
        let client = self.register_factory_v1();
        let new_hash = self
            .env
            .deployer()
            .upload_contract_wasm(built_wasm().as_slice());
        client.upgrade(&new_hash);
        assert_eq!(executable_hash(&client.address), new_hash.to_array());
        let v1_hash = BytesN::from_array(&self.env, &hex32(SMOL_V1_WASM_HASH));
        (client, new_hash, v1_hash)
    }

    fn register_factory_from(&self, wasm: &[u8]) -> ContractClient<'_> {
        let factory = Address::from_str(&self.env, SMOL_FACTORY);
        self.env.register_at(
            &factory,
            wasm,
            ContractArgs::__constructor(&self.admin, &self.comet_wasm, &self.kale),
        );
        ContractClient::new(&self.env, &factory)
    }

    fn kale_balance(&self, id: &Address) -> i128 {
        token::Client::new(&self.env, &self.kale).balance(id)
    }

    fn fund(&self, id: &Address, amount: i128) {
        token::StellarAssetClient::new(&self.env, &self.kale).mint(id, &amount);
    }

    /// (asset bytes, salt, expected SAC, expected pool) for golden track `idx`.
    fn track(&self, idx: usize) -> (Bytes, BytesN<32>, Address, Address) {
        let (id, sac, pool) = GOLDEN[idx];
        (
            asset_bytes(&self.env, &track_asset(id, &self.admin)),
            BytesN::from_array(&self.env, &hex32(id)),
            Address::from_str(&self.env, sac),
            Address::from_str(&self.env, pool),
        )
    }

    /// A pool that does not trade: each swap sends `deliver` of `token` from the pool's own
    /// balance to the user and reports `(claim, 1)`, whatever it was asked for.
    fn lying_pool(&self, token: &Address, deliver: i128, claim: i128) -> Address {
        let pool = self
            .env
            .register(mock_pool::MockPool, (token.clone(), deliver, claim));
        if deliver > 0 {
            token::StellarAssetClient::new(&self.env, token).mint(&pool, &(10 * deliver));
        }
        pool
    }

    /// Coin golden tracks 0 and 1 and fund a fresh buyer with KALE.
    fn swap_setup(&self, client: &ContractClient) -> (Address, Vec<Address>, Vec<Address>) {
        let env = &self.env;
        let (a0, s0, sac0, pool0) = self.track(0);
        let (a1, s1, sac1, pool1) = self.track(1);
        client.coin_batch(
            &self.user,
            &vec![env, a0, a1],
            &vec![env, s0, s1],
            &vec![env, None, None],
        );
        let buyer = Address::generate(env);
        self.fund(&buyer, 10 * MINT_FEE);
        (buyer, vec![env, pool0, pool1], vec![env, sac0, sac1])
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

/// Deploy the SAC for a classic asset, as anyone can on mainnet (no authorization needed).
fn deploy_sac(env: &Env, asset: Asset) -> Address {
    env.host()
        .invoke_function(HostFunction::CreateContract(CreateContractArgs {
            contract_id_preimage: ContractIdPreimage::Asset(asset),
            executable: xdr::ContractExecutable::StellarAsset,
        }))
        .unwrap()
        .try_into_val(env)
        .unwrap()
}

fn hex32(s: &str) -> [u8; 32] {
    assert_eq!(s.len(), 64);
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
    }
    out
}

/// Asset for a track: `credit_alphanum12(code = first 12 hex chars of the id, issuer)`,
/// exactly as `deriveMintPair` builds `new Asset(id.slice(0, 12), SMOL_ISSUER)`.
fn track_asset(id: &str, issuer: &Address) -> Asset {
    let mut code = [0u8; 12];
    code.copy_from_slice(&id.as_bytes()[..12]);
    asset12(AssetCode12(code), issuer)
}

fn asset12(code: AssetCode12, issuer: &Address) -> Asset {
    Asset::CreditAlphanum12(AlphaNum12 {
        asset_code: code,
        issuer: account_id(issuer),
    })
}

fn asset_bytes(env: &Env, asset: &Asset) -> Bytes {
    Bytes::from_slice(env, &asset.to_xdr(Limits::none()).unwrap())
}

fn asset12_bytes(env: &Env, code: AssetCode12, issuer: &Address) -> Bytes {
    asset_bytes(env, &asset12(code, issuer))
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

/// An asset that this factory's admin did not issue (the KALE issuer issues it).
fn foreign_asset_bytes(env: &Env) -> Bytes {
    asset12_bytes(
        env,
        counter_to_ascii(424242),
        &Address::from_str(env, KALE_ISSUER),
    )
}

fn salt(env: &Env, n: u8) -> BytesN<32> {
    BytesN::from_array(env, &[n; 32])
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

/// Expected instance storage for raw `Symbol` keys and the given values, sorted by key.
fn raw_symbol_storage(env: &Env, kv: &[(&str, Val)]) -> StdVec<(StdVec<u8>, StdVec<u8>)> {
    let mut kv: StdVec<(ScVal, ScVal)> = kv
        .iter()
        .map(|(k, v)| {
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
}

fn executable_hash(contract: &Address) -> [u8; 32] {
    match contract.executable() {
        Some(soroban_sdk::Executable::Wasm(hash)) => hash.to_array(),
        other => panic!("unexpected executable for {contract:?}: {other:?}"),
    }
}

/// TTL of an uploaded Wasm, looked up by hash (it need not be any contract's current code).
fn code_ttl_by_hash(env: &Env, hash: &BytesN<32>) -> u32 {
    let key = LedgerKey::ContractCode(LedgerKeyContractCode {
        hash: xdr::Hash(hash.to_array()),
    });
    let (_, live_until) = env.host().get_ledger_entry(&Rc::new(key)).unwrap().unwrap();
    live_until.unwrap() - env.ledger().sequence()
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

// --- errors and authorization -------------------------------------------------

fn sdk_error(e: Error) -> SdkError {
    SdkError::from_contract_error(e as u32)
}

/// The error of a failed `try_*` call.
fn expect_err<T: Debug, C: Debug>(
    res: Result<Result<T, C>, Result<SdkError, InvokeError>>,
) -> SdkError {
    match res {
        Err(Ok(e)) => e,
        other => panic!("expected the call to fail, got {other:?}"),
    }
}

/// Assert that a `try_*` call was rejected because `who` did not authorize it.
///
/// `try_call` reports every non-contract host error as `Error(Context, InvalidAction)`, so
/// the diagnostic log of the call is checked for the underlying `Error(Auth, InvalidAction)`
/// "Unauthorized function call for address" naming `who`.
fn assert_denied<T: Debug, C: Debug>(
    env: &Env,
    res: Result<Result<T, C>, Result<SdkError, InvokeError>>,
    who: &Address,
) {
    assert_eq!(
        expect_err(res),
        SdkError::from_type_and_code(ScErrorType::Context, ScErrorCode::InvalidAction)
    );
    let auth_error = ScVal::Error(ScError::Auth(ScErrorCode::InvalidAction));
    let message = ScVal::String(ScString(
        "Unauthorized function call for address".try_into().unwrap(),
    ));
    let who_val = ScVal::Address(ScAddress::from(who));
    let events = env.host().get_diagnostic_events().unwrap();
    let denied = events.0.iter().any(|e| {
        let xdr::ContractEventBody::V0(body) = &e.event.body;
        body.topics.last() == Some(&auth_error)
            && matches!(&body.data, ScVal::Vec(Some(v))
                if v.len() >= 2 && v[0] == message && v[1] == who_val)
    });
    assert!(
        denied,
        "call was not rejected for missing authorization by {who:?}"
    );
}

/// Authorize exactly one root invocation by `signer` for the next calls (no other auths).
/// An account (G...) signs as the transaction source account, as the admin does on
/// mainnet; a contract signer uses a mock authorization entry.
fn sign_only(env: &Env, signer: &Address, contract: &Address, fn_name: &str, args: Vec<Val>) {
    match ScAddress::from(signer) {
        ScAddress::Account(account_id) => {
            env.host().set_source_account(account_id).unwrap();
            let args: StdVec<ScVal> = args
                .iter()
                .map(|v| ScVal::try_from_val(env, &v).unwrap())
                .collect();
            env.set_auths(&[SorobanAuthorizationEntry {
                credentials: SorobanCredentials::SourceAccount,
                root_invocation: SorobanAuthorizedInvocation {
                    function: SorobanAuthorizedFunction::ContractFn(InvokeContractArgs {
                        contract_address: ScAddress::from(contract),
                        function_name: ScSymbol(fn_name.try_into().unwrap()),
                        args: args.try_into().unwrap(),
                    }),
                    sub_invocations: Default::default(),
                },
            }]);
        }
        _ => env.mock_auths(&[MockAuth {
            address: signer,
            invoke: &MockAuthInvoke {
                contract,
                fn_name,
                args,
                sub_invokes: &[],
            },
        }]),
    }
}

/// (signer, root function) of every authorization the last invocation required.
fn root_auths(env: &Env) -> StdVec<(Address, Symbol)> {
    env.auths()
        .into_iter()
        .filter_map(|(address, invocation)| match invocation.function {
            AuthorizedFunction::Contract((_, name, _)) => Some((address, name)),
            _ => None,
        })
        .collect()
}

fn assert_root_auths(env: &Env, expected: &[(&Address, &str)]) {
    let got = root_auths(env);
    let want: StdVec<(Address, Symbol)> = expected
        .iter()
        .map(|(a, f)| ((*a).clone(), Symbol::new(env, f)))
        .collect();
    assert_eq!(got.len(), want.len(), "auths: {got:?}");
    for w in &want {
        assert!(got.contains(w), "missing auth {w:?} in {got:?}");
    }
}

// --- events, markers and TTLs ---------------------------------------------------

fn events_of(env: &Env, contract: &Address) -> StdVec<xdr::ContractEvent> {
    env.events()
        .all()
        .filter_by_contract(contract)
        .events()
        .to_vec()
}

fn marker_key(env: &Env, sac: &Address) -> (Symbol, Address) {
    (Symbol::new(env, "coined"), sac.clone())
}

fn has_marker(env: &Env, factory: &Address, sac: &Address) -> bool {
    env.as_contract(factory, || {
        env.storage().persistent().has(&marker_key(env, sac))
    })
}

fn marker_ttl(env: &Env, factory: &Address, sac: &Address) -> u32 {
    env.as_contract(factory, || {
        env.storage().persistent().get_ttl(&marker_key(env, sac))
    })
}

fn instance_ttl(env: &Env, contract: &Address) -> u32 {
    env.deployer().get_contract_instance_ttl(contract)
}

fn advance(env: &Env, ledgers: u32) {
    env.ledger().with_mut(|li| li.sequence_number += ledgers);
}

fn none_fees(env: &Env, n: u32) -> Vec<Option<FeeRule>> {
    let mut fees = Vec::new(env);
    for _ in 0..n {
        fees.push_back(None);
    }
    fees
}

/// A caller-supplied pool that lies: it ignores its arguments (including `min_amount_out`),
/// sends `deliver` of its configured token to the user and reports `(claim, 1)`.
#[allow(clippy::too_many_arguments)]
mod mock_pool {
    use crate::comet::FeeRecipient;
    use soroban_sdk::{Address, Env, Vec, contract, contractimpl, symbol_short, token};

    #[contract]
    pub struct MockPool;

    #[contractimpl]
    impl MockPool {
        pub fn __constructor(env: Env, token: Address, deliver: i128, claim: i128) {
            env.storage()
                .instance()
                .set(&symbol_short!("cfg"), &(token, deliver, claim));
        }

        pub fn swap_exact_amount_in(
            env: Env,
            _token_in: Address,
            _token_amount_in: i128,
            _token_out: Address,
            _min_amount_out: i128,
            _max_price: i128,
            user: Address,
            _trade_recipients: Option<Vec<FeeRecipient>>,
        ) -> (i128, i128) {
            let (token, deliver, claim): (Address, i128, i128) =
                env.storage().instance().get(&symbol_short!("cfg")).unwrap();
            if deliver > 0 {
                token::Client::new(&env, &token).transfer(
                    &env.current_contract_address(),
                    &user,
                    &deliver,
                );
            }
            (claim, 1)
        }
    }
}

// ---------------------------------------------------------------------------
// Basics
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
fn test_error_codes_are_stable() {
    let codes = [
        (Error::NotInitialized, 1),
        (Error::Unauthorized, 2),
        (Error::InvalidVectorLen, 3),
        (Error::EmptyBatch, 4),
        (Error::InvalidAmount, 5),
        (Error::SacAdminMismatch, 6),
        (Error::AlreadyCoined, 7),
        (Error::NoPendingOwner, 8),
        (Error::InvalidSlippage, 9),
        (Error::InvalidToken, 10),
    ];
    for (error, code) in codes {
        assert_eq!(error as u32, code);
        assert_eq!(SdkError::from(error), SdkError::from_contract_error(code));
    }
}

#[test]
fn test_get_config() {
    let w = World::new(false);
    let client = w.register_factory();
    assert_eq!(
        client.get_config(),
        Config {
            admin: w.admin.clone(),
            owner: None,
            pending_owner: None,
            comet_wasm: w.comet_wasm.clone(),
            base_asset: w.kale.clone(),
        }
    );
    // The constructor writes exactly the three v1 raw-Symbol keys.
    let env = &w.env;
    assert_eq!(
        instance_storage(env, &client.address),
        raw_symbol_storage(
            env,
            &[
                ("admin", w.admin.to_val()),
                ("base_asset", w.kale.to_val()),
                ("comet_wasm", w.comet_wasm.to_val()),
            ]
        )
    );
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

    let (token_0, pool_0) = client.coin_it(&w.user, &asset_0, &salt(env, 1), &None);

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
    let (token_1, pool_1) =
        client.coin_it(&w.user, &asset_1, &salt(env, 2), &Some(fee_rule.clone()));
    assert_ne!(token_0, token_1);
    assert_ne!(pool_0, pool_1);
    assert_eq!(
        CometClient::new(env, &pool_1).get_fee_rule(),
        Some(fee_rule)
    );
    assert_eq!(w.kale_balance(&w.user), USER_KALE - 2 * MINT_FEE);

    // Re-coining an already coined asset fails, even with a new salt (v1 re-used the SAC
    // and minted again). Nothing is minted or charged.
    assert_eq!(
        expect_err(client.try_coin_it(&w.user, &asset_0, &salt(env, 3), &None)),
        sdk_error(Error::AlreadyCoined)
    );
    assert_eq!(token_0_client.balance(&w.user), COIN_AMOUNT);
    assert_eq!(w.kale_balance(&w.user), USER_KALE - 2 * MINT_FEE);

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

// ---------------------------------------------------------------------------
// Golden addresses and batch order
// ---------------------------------------------------------------------------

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

/// All five golden vectors through `coin_batch` (input order) and `coin_them` (reverse).
#[test]
fn test_golden_batch_order() {
    for input_order in [true, false] {
        let w = World::new(false);
        let env = &w.env;
        let client = w.register_factory();

        let mut assets = Vec::new(env);
        let mut salts = Vec::new(env);
        let mut expected = Vec::new(env);
        for idx in 0..GOLDEN.len() {
            let (a, s, sac, pool) = w.track(idx);
            assets.push_back(a);
            salts.push_back(s);
            expected.push_back((sac, pool));
        }
        let fees = none_fees(env, 5);

        let got = if input_order {
            client.coin_batch(&w.user, &assets, &salts, &fees)
        } else {
            client.coin_them(&w.user, &assets, &salts, &fees)
        };
        let mut want = Vec::new(env);
        for pair in expected.iter() {
            if input_order {
                want.push_back(pair);
            } else {
                want.push_front(pair);
            }
        }
        assert_eq!(got, want);

        // One `Coined` event per item, in processing (input) order.
        let coined: StdVec<_> = expected
            .iter()
            .map(|(sac, pool)| {
                Coined {
                    sac,
                    user: w.user.clone(),
                    pool,
                }
                .to_xdr(env, &client.address)
            })
            .collect();
        assert_eq!(events_of(env, &client.address), coined);
        assert_eq!(w.kale_balance(&w.user), USER_KALE - 5 * MINT_FEE);
    }
}

#[test]
fn test_batch_coin_validation() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();

    let (a0, s0, sac0, _) = w.track(0);
    let (a1, s1, sac1, _) = w.track(1);
    let two_assets = vec![env, a0.clone(), a1.clone()];
    let two_salts = vec![env, s0.clone(), s1.clone()];

    for input_order in [false, true] {
        let call = |a: &Vec<Bytes>, s: &Vec<BytesN<32>>, f: &Vec<Option<FeeRule>>| {
            expect_err(if input_order {
                client.try_coin_batch(&w.user, a, s, f)
            } else {
                client.try_coin_them(&w.user, a, s, f)
            })
        };
        // v1 silently truncated these; they now fail.
        let bad_len = sdk_error(Error::InvalidVectorLen);
        assert_eq!(call(&two_assets, &two_salts, &none_fees(env, 1)), bad_len);
        assert_eq!(
            call(&two_assets, &vec![env, s0.clone()], &none_fees(env, 2)),
            bad_len
        );
        assert_eq!(
            call(&vec![env, a0.clone()], &two_salts, &none_fees(env, 2)),
            bad_len
        );
        assert_eq!(
            call(&Vec::new(env), &vec![env, s0.clone()], &none_fees(env, 1)),
            bad_len
        );
        assert_eq!(
            call(&Vec::new(env), &Vec::new(env), &none_fees(env, 0)),
            sdk_error(Error::EmptyBatch)
        );
    }

    // Nothing was coined or charged.
    assert_eq!(w.kale_balance(&w.user), USER_KALE);
    assert!(sac0.executable().is_none() && sac1.executable().is_none());
}

// ---------------------------------------------------------------------------
// Swaps
// ---------------------------------------------------------------------------

#[test]
fn test_swap_them_in() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();
    let (buyer, pools, sacs) = w.swap_setup(&client);
    let (pool0, pool1) = (pools.get(0).unwrap(), pools.get(1).unwrap());
    let (sac0, sac1) = (sacs.get(0).unwrap(), sacs.get(1).unwrap());

    // Three pools but two tokens: v1 truncated to two swaps; this now fails.
    let three_pools = vec![env, pool0.clone(), pool1.clone(), pool0.clone()];
    assert_eq!(
        expect_err(client.try_swap_them_in(&buyer, &three_pools, &sacs, &SWAP_IN, &None)),
        sdk_error(Error::InvalidVectorLen)
    );
    assert_eq!(
        expect_err(client.try_swap_them_in(
            &buyer,
            &Vec::new(env),
            &Vec::new(env),
            &SWAP_IN,
            &None
        )),
        sdk_error(Error::EmptyBatch)
    );
    for amount in [0, -1, i128::MIN] {
        assert_eq!(
            expect_err(client.try_swap_them_in(&buyer, &pools, &sacs, &amount, &None)),
            sdk_error(Error::InvalidAmount)
        );
    }
    assert_eq!(w.kale_balance(&buyer), 10 * MINT_FEE);

    client.swap_them_in(&buyer, &pools, &sacs, &SWAP_IN, &None);
    let events = events_of(env, &client.address);
    assert_root_auths(env, &[(&buyer, "swap_them_in")]);

    let out0 = token::Client::new(env, &sac0).balance(&buyer);
    let out1 = token::Client::new(env, &sac1).balance(&buyer);
    assert!(out0 > 0 && out1 > 0);
    assert_eq!(w.kale_balance(&buyer), 10 * MINT_FEE - 2 * SWAP_IN);
    assert_eq!(w.kale_balance(&pool0), MINT_FEE + SWAP_IN);
    assert_eq!(w.kale_balance(&pool1), MINT_FEE + SWAP_IN);

    let swapped = BatchSwapped {
        user: buyer.clone(),
        token_amount_in: SWAP_IN,
        comet_addresses: pools.clone(),
        amounts_out: vec![env, out0, out1],
    };
    assert_eq!(events, [swapped.to_xdr(env, &client.address)]);
}

#[test]
fn test_swap_them_in_v2() {
    // The buyer already holds `HELD` of token 0 in every world, so a returned amount can only
    // match a balance delta, never a balance.
    const HELD: i128 = 7;

    // Quote: world A with zero minimums.
    let a = World::new(false);
    let ca = a.register_factory();
    let (buyer_a, pools_a, sacs_a) = a.swap_setup(&ca);
    token::Client::new(&a.env, &sacs_a.get(0).unwrap()).transfer(&a.user, &buyer_a, &HELD);
    let quoted = ca.swap_them_in_v2(
        &buyer_a,
        &pools_a,
        &sacs_a,
        &SWAP_IN,
        &vec![&a.env, 0, 0],
        &None,
    );
    let events = events_of(&a.env, &ca.address);
    assert_root_auths(&a.env, &[(&buyer_a, "swap_them_in_v2")]);
    let quoted: StdVec<(i128, i128)> = quoted.iter().collect();
    assert_eq!(quoted.len(), 2);
    for (i, (amount_out, price)) in quoted.iter().enumerate() {
        // The returned amount is what the buyer actually received in this call.
        let sac = sacs_a.get(i as u32).unwrap();
        let held = if i == 0 { HELD } else { 0 };
        assert_eq!(
            token::Client::new(&a.env, &sac).balance(&buyer_a),
            held + *amount_out
        );
        assert!(*amount_out > 0 && *price > 0);
    }
    let swapped = BatchSwapped {
        user: buyer_a.clone(),
        token_amount_in: SWAP_IN,
        comet_addresses: pools_a.clone(),
        amounts_out: vec![&a.env, quoted[0].0, quoted[1].0],
    };
    assert_eq!(events, [swapped.to_xdr(&a.env, &ca.address)]);

    // World B, identical state: one unit over the quote on leg 2 fails with Comet's
    // ErrLimitOut and moves nothing; the exact quote passes and returns the same tuples.
    let b = World::new(false);
    let env = &b.env;
    let cb = b.register_factory();
    let (buyer, pools, sacs) = b.swap_setup(&cb);
    let sac0 = token::Client::new(env, &sacs.get(0).unwrap());
    sac0.transfer(&b.user, &buyer, &HELD);
    let (q0, q1) = (quoted[0].0, quoted[1].0);
    assert_eq!(
        expect_err(cb.try_swap_them_in_v2(
            &buyer,
            &pools,
            &sacs,
            &SWAP_IN,
            &vec![env, q0, q1 + 1],
            &None
        )),
        SdkError::from_contract_error(COMET_ERR_LIMIT_OUT)
    );
    assert_eq!(
        expect_err(cb.try_swap_them_in_v2(
            &buyer,
            &pools,
            &sacs,
            &SWAP_IN,
            &vec![env, q0 + 1, 0],
            &None
        )),
        SdkError::from_contract_error(COMET_ERR_LIMIT_OUT)
    );
    assert_eq!(b.kale_balance(&buyer), 10 * MINT_FEE);

    // Validation.
    let v2 = |p: &Vec<Address>, t: &Vec<Address>, amount: i128, mins: &Vec<i128>| {
        expect_err(cb.try_swap_them_in_v2(&buyer, p, t, &amount, mins, &None))
    };
    let bad_len = sdk_error(Error::InvalidVectorLen);
    assert_eq!(v2(&pools, &sacs, SWAP_IN, &vec![env, 0]), bad_len);
    assert_eq!(v2(&pools, &sacs, SWAP_IN, &vec![env, 0, 0, 0]), bad_len);
    assert_eq!(
        v2(
            &pools,
            &vec![env, sacs.get(0).unwrap()],
            SWAP_IN,
            &vec![env, 0, 0]
        ),
        bad_len
    );
    assert_eq!(
        v2(&Vec::new(env), &Vec::new(env), SWAP_IN, &Vec::new(env)),
        sdk_error(Error::EmptyBatch)
    );
    for amount in [0, -1] {
        assert_eq!(
            v2(&pools, &sacs, amount, &vec![env, 0, 0]),
            sdk_error(Error::InvalidAmount)
        );
    }
    assert_eq!(
        v2(&pools, &sacs, SWAP_IN, &vec![env, 0, -1]),
        sdk_error(Error::InvalidSlippage)
    );
    assert_eq!(b.kale_balance(&buyer), 10 * MINT_FEE);

    let got: StdVec<(i128, i128)> = cb
        .swap_them_in_v2(&buyer, &pools, &sacs, &SWAP_IN, &vec![env, q0, q1], &None)
        .iter()
        .collect();
    assert_eq!(got, quoted);
    assert_eq!(sac0.balance(&buyer), HELD + q0);

    // Two legs on the same pool and token are measured one at a time: the second buys less
    // at the higher price, and the two deltas add up to the balance change.
    let pool0 = pools.get(0).unwrap();
    let token0 = sacs.get(0).unwrap();
    let held = sac0.balance(&buyer);
    let twice = cb.swap_them_in_v2(
        &buyer,
        &vec![env, pool0.clone(), pool0.clone()],
        &vec![env, token0.clone(), token0.clone()],
        &SWAP_IN,
        &vec![env, 1, 1],
        &None,
    );
    let events = events_of(env, &cb.address);
    let ((r1, p1), (r2, p2)) = (twice.get(0).unwrap(), twice.get(1).unwrap());
    // Comet reports the spot price in coarse units, so it may not visibly move.
    assert!(0 < r2 && r2 < r1 && p1 <= p2);
    assert_eq!(sac0.balance(&buyer), held + r1 + r2);
    let swapped = BatchSwapped {
        user: buyer.clone(),
        token_amount_in: SWAP_IN,
        comet_addresses: vec![env, pool0.clone(), pool0],
        amounts_out: vec![env, r1, r2],
    };
    assert_eq!(events, [swapped.to_xdr(env, &cb.address)]);

    // World C: the v1 `swap_them_in` (no limit) moves exactly the same amounts.
    let c = World::new(false);
    let cc = c.register_factory();
    let (buyer_c, pools_c, sacs_c) = c.swap_setup(&cc);
    cc.swap_them_in(&buyer_c, &pools_c, &sacs_c, &SWAP_IN, &None);
    for (i, (amount_out, _)) in quoted.iter().enumerate() {
        let sac = sacs_c.get(i as u32).unwrap();
        assert_eq!(
            token::Client::new(&c.env, &sac).balance(&buyer_c),
            *amount_out
        );
    }
}

/// Review finding 1: the factory never trusts what a caller-supplied pool reports. Each leg's
/// output is the user's measured balance increase in `tokens_out[i]`; the minimum is
/// enforced on it, and it is what the call returns and `BatchSwapped` carries.
#[test]
fn test_swap_measures_delivery_not_pool_claims() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();
    let (buyer, pools, sacs) = w.swap_setup(&client);
    let pool0 = pools.get(0).unwrap();
    let (sac0, sac1) = (sacs.get(0).unwrap(), sacs.get(1).unwrap());
    let token0 = token::Client::new(env, &sac0);
    let token1 = token::Client::new(env, &sac1);
    // The buyer already holds some of token 0, so a balance is never mistaken for a delivery.
    token0.transfer(&w.user, &buyer, &7);
    let balances = || {
        (
            w.kale_balance(&buyer),
            token0.balance(&buyer),
            token1.balance(&buyer),
        )
    };
    let start = balances();

    let claim = 1_000_000 * STROOP;
    let slippage = sdk_error(Error::InvalidSlippage);
    let one_leg = |pool: &Address, token: &Address, min: i128| {
        client.try_swap_them_in_v2(
            &buyer,
            &vec![env, pool.clone()],
            &vec![env, token.clone()],
            &SWAP_IN,
            &vec![env, min],
            &None,
        )
    };

    // Delivers nothing and claims a lot: any positive minimum is rejected.
    let zero = w.lying_pool(&sac0, 0, claim);
    for min in [1, 5, claim] {
        assert_eq!(expect_err(one_leg(&zero, &sac0, min)), slippage, "{min}");
    }
    // Delivers 5 and claims a lot: a minimum of 6 is rejected.
    let short = w.lying_pool(&sac0, 5, claim);
    assert_eq!(expect_err(one_leg(&short, &sac0, 6)), slippage);
    // Delivers a different token than the one asked for: nothing of `sac0` arrived.
    let wrong = w.lying_pool(&sac1, 100, 100);
    assert_eq!(expect_err(one_leg(&wrong, &sac0, 1)), slippage);
    // A lying leg fails the whole call, including an honest Comet leg before it.
    assert_eq!(
        expect_err(client.try_swap_them_in_v2(
            &buyer,
            &vec![env, pool0.clone(), zero.clone()],
            &vec![env, sac0.clone(), sac0.clone()],
            &SWAP_IN,
            &vec![env, 1, 1],
            &None
        )),
        slippage
    );
    assert_eq!(balances(), start);

    // Exactly the minimum was delivered: accepted. The call returns and emits the 5 that
    // arrived, not the pool's claim.
    assert_eq!(
        client.swap_them_in_v2(
            &buyer,
            &vec![env, short.clone()],
            &vec![env, sac0.clone()],
            &SWAP_IN,
            &vec![env, 5],
            &None
        ),
        vec![env, (5, 1)]
    );
    let batch = |pools: &[&Address], amounts_out: &[i128]| -> xdr::ContractEvent {
        let mut comet_addresses = Vec::new(env);
        for pool in pools {
            comet_addresses.push_back((*pool).clone());
        }
        let mut amounts = Vec::new(env);
        for amount in amounts_out {
            amounts.push_back(*amount);
        }
        BatchSwapped {
            user: buyer.clone(),
            token_amount_in: SWAP_IN,
            comet_addresses,
            amounts_out: amounts,
        }
        .to_xdr(env, &client.address)
    };
    assert_eq!(events_of(env, &client.address), [batch(&[&short], &[5])]);
    assert_eq!(token0.balance(&buyer), start.1 + 5);

    // A minimum of 0 means no limit (the v1 semantics): zero delivery passes but is
    // reported as 0.
    assert_eq!(
        client.swap_them_in_v2(
            &buyer,
            &vec![env, zero.clone()],
            &vec![env, sac0.clone()],
            &SWAP_IN,
            &vec![env, 0],
            &None
        ),
        vec![env, (0, 1)]
    );
    assert_eq!(events_of(env, &client.address), [batch(&[&zero], &[0])]);

    // The v1 entrypoint emits measured amounts too.
    client.swap_them_in(
        &buyer,
        &vec![env, short.clone(), zero.clone()],
        &vec![env, sac0.clone(), sac0.clone()],
        &SWAP_IN,
        &None,
    );
    assert_eq!(
        events_of(env, &client.address),
        [batch(&[&short, &zero], &[5, 0])]
    );
    assert_eq!(token0.balance(&buyer), start.1 + 10);
}

/// `tokens_out` entries must be Stellar Asset Contracts other than the base asset: only a
/// SAC's balance can be trusted for the measurement, and KALE for KALE is not a buy.
#[test]
fn test_swap_rejects_untrusted_tokens() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();
    let (buyer, pools, sacs) = w.swap_setup(&client);
    let sac0 = sacs.get(0).unwrap();
    let invalid = sdk_error(Error::InvalidToken);

    for bad in [
        w.lying_pool(&sac0, 0, 1), // a contract that is not a SAC
        Address::generate(env),    // no contract at all
        w.admin.clone(),           // an account
        w.kale.clone(),            // the base asset
    ] {
        // As the second leg, after a valid first leg.
        let tokens = vec![env, sac0.clone(), bad];
        assert_eq!(
            expect_err(client.try_swap_them_in(&buyer, &pools, &tokens, &SWAP_IN, &None)),
            invalid
        );
        assert_eq!(
            expect_err(client.try_swap_them_in_v2(
                &buyer,
                &pools,
                &tokens,
                &SWAP_IN,
                &vec![env, 0, 0],
                &None
            )),
            invalid
        );
    }
    assert_eq!(w.kale_balance(&buyer), 10 * MINT_FEE);
    assert_eq!(token::Client::new(env, &sac0).balance(&buyer), 0);
}

// ---------------------------------------------------------------------------
// Authorization and the owner role
// ---------------------------------------------------------------------------

/// Every state-changing entrypoint fails without authorization, and records exactly the
/// expected signers when authorized.
#[test]
fn test_entrypoints_require_auth() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory_wasm();

    // Prerequisites: a coined pool and a pending owner.
    let (a0, s0, sac0, pool0) = w.track(0);
    client.coin_it(&w.user, &a0, &s0, &None);
    let cold = Address::generate(env);
    client.propose_owner(&cold);

    let (a1, s1, _, _) = w.track(1);
    let (a2, s2, _, _) = w.track(2);
    let (a3, s3, _, _) = w.track(3);
    let pools = vec![env, pool0.clone()];
    let sacs = vec![env, sac0.clone()];
    let mins = vec![env, 0];

    env.set_auths(&[]);
    assert_denied(env, client.try_update(&None, &None, &None), &w.admin);
    assert_denied(env, client.try_upgrade(&w.comet_wasm), &w.admin);
    assert_denied(env, client.try_propose_owner(&cold), &w.admin);
    assert_denied(env, client.try_accept_owner(), &cold);
    assert_denied(env, client.try_coin_it(&w.user, &a1, &s1, &None), &w.user);
    assert_denied(
        env,
        client.try_coin_them(
            &w.user,
            &vec![env, a1.clone()],
            &vec![env, s1.clone()],
            &none_fees(env, 1),
        ),
        &w.user,
    );
    assert_denied(
        env,
        client.try_coin_batch(
            &w.user,
            &vec![env, a1.clone()],
            &vec![env, s1.clone()],
            &none_fees(env, 1),
        ),
        &w.user,
    );
    assert_denied(
        env,
        client.try_swap_them_in(&w.user, &pools, &sacs, &SWAP_IN, &None),
        &w.user,
    );
    assert_denied(
        env,
        client.try_swap_them_in_v2(&w.user, &pools, &sacs, &SWAP_IN, &mins, &None),
        &w.user,
    );

    // The user alone cannot coin: the admin must co-sign.
    sign_only(
        env,
        &w.user,
        &client.address,
        "coin_it",
        (w.user.clone(), a1.clone(), s1.clone(), None::<FeeRule>).into_val(env),
    );
    assert_denied(env, client.try_coin_it(&w.user, &a1, &s1, &None), &w.admin);

    // Authorized: coin entrypoints need the user and the admin, swaps the user, the
    // owner-gated entrypoints the admin (no owner yet), accept_owner the pending owner.
    env.mock_all_auths();
    client.coin_it(&w.user, &a1, &s1, &None);
    assert_root_auths(env, &[(&w.user, "coin_it"), (&w.admin, "coin_it")]);
    client.coin_them(&w.user, &vec![env, a2], &vec![env, s2], &none_fees(env, 1));
    assert_root_auths(env, &[(&w.user, "coin_them"), (&w.admin, "coin_them")]);
    client.coin_batch(&w.user, &vec![env, a3], &vec![env, s3], &none_fees(env, 1));
    assert_root_auths(env, &[(&w.user, "coin_batch"), (&w.admin, "coin_batch")]);
    client.swap_them_in(&w.user, &pools, &sacs, &SWAP_IN, &None);
    assert_root_auths(env, &[(&w.user, "swap_them_in")]);
    client.swap_them_in_v2(&w.user, &pools, &sacs, &SWAP_IN, &mins, &None);
    assert_root_auths(env, &[(&w.user, "swap_them_in_v2")]);
    client.update(&None, &None, &None);
    assert_root_auths(env, &[(&w.admin, "update")]);
    client.propose_owner(&cold);
    assert_root_auths(env, &[(&w.admin, "propose_owner")]);
    client.accept_owner();
    assert_root_auths(env, &[(&cold, "accept_owner")]);
    client.upgrade(&w.comet_wasm);
    assert_root_auths(env, &[(&cold, "upgrade")]);
}

#[test]
fn test_update_and_upgrade_require_admin() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();
    let factory = client.address.clone();

    // Without mocked auths, the admin signature is required.
    env.set_auths(&[]);
    assert!(client.try_update(&None, &None, &None).is_err());
    assert!(client.try_upgrade(&w.comet_wasm).is_err());

    // With the admin's auth, update rotates each value independently.
    env.mock_all_auths();
    let new_comet = BytesN::from_array(env, &[7; 32]);
    let new_base = Address::generate(env);
    client.update(&None, &Some(new_comet.clone()), &None);
    client.update(&None, &None, &Some(new_base.clone()));
    let new_admin = Address::generate(env);
    client.update(&Some(new_admin.clone()), &None, &None);
    let events = events_of(env, &factory);
    assert_eq!(
        env.auths()[0].0,
        w.admin,
        "update must be authorized by the previous admin"
    );
    env.as_contract(&factory, || {
        let storage = env.storage().instance();
        let admin: Address = storage.get(&Symbol::new(env, "admin")).unwrap();
        let comet: BytesN<32> = storage.get(&Symbol::new(env, "comet_wasm")).unwrap();
        let base: Address = storage.get(&Symbol::new(env, "base_asset")).unwrap();
        let owner: Address = storage.get(&Symbol::new(env, "owner")).unwrap();
        assert_eq!(admin, new_admin);
        assert_eq!(comet, new_comet);
        assert_eq!(base, new_base);
        // Rotating the admin pinned the owner to the authorizing (previous) admin.
        assert_eq!(owner, w.admin);
    });
    assert_eq!(
        events,
        [ConfigUpdated {
            admin: new_admin,
            owner: Some(w.admin.clone()),
            pending_owner: None,
            comet_wasm: new_comet,
            base_asset: new_base,
        }
        .to_xdr(env, &factory)]
    );
}

#[test]
fn test_owner_handoff() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory_wasm();
    let factory = client.address.clone();
    let cold = Address::generate(env);
    let mallory = Address::generate(env);
    let no_args = || Vec::<Val>::new(env);

    // No owner yet: the admin proposes.
    sign_only(
        env,
        &w.admin,
        &factory,
        "propose_owner",
        (cold.clone(),).into_val(env),
    );
    client.propose_owner(&cold);
    assert_eq!(
        events_of(env, &factory),
        [OwnerProposed {
            pending_owner: cold.clone(),
            proposed_by: w.admin.clone(),
        }
        .to_xdr(env, &factory)]
    );
    let config = client.get_config();
    assert_eq!(
        (config.owner, config.pending_owner),
        (None, Some(cold.clone()))
    );

    // Only the pending owner can accept.
    for signer in [&mallory, &w.admin] {
        sign_only(env, signer, &factory, "accept_owner", no_args());
        assert_denied(env, client.try_accept_owner(), &cold);
    }
    sign_only(env, &cold, &factory, "accept_owner", no_args());
    client.accept_owner();
    assert_eq!(
        events_of(env, &factory),
        [OwnerAccepted {
            owner: cold.clone(),
            previous_owner: None,
        }
        .to_xdr(env, &factory)]
    );
    let config = client.get_config();
    assert_eq!(
        (config.owner, config.pending_owner),
        (Some(cold.clone()), None)
    );
    // The proposal is consumed.
    sign_only(env, &cold, &factory, "accept_owner", no_args());
    assert_eq!(
        expect_err(client.try_accept_owner()),
        sdk_error(Error::NoPendingOwner)
    );

    // The admin is locked out of update, upgrade and propose_owner.
    let update_args = (None::<Address>, None::<BytesN<32>>, None::<Address>);
    sign_only(
        env,
        &w.admin,
        &factory,
        "update",
        update_args.clone().into_val(env),
    );
    assert_denied(env, client.try_update(&None, &None, &None), &cold);
    sign_only(
        env,
        &w.admin,
        &factory,
        "upgrade",
        (w.comet_wasm.clone(),).into_val(env),
    );
    assert_denied(env, client.try_upgrade(&w.comet_wasm), &cold);
    sign_only(
        env,
        &w.admin,
        &factory,
        "propose_owner",
        (mallory.clone(),).into_val(env),
    );
    assert_denied(env, client.try_propose_owner(&mallory), &cold);

    // ... but keeps minting.
    let (a0, s0, sac0, pool0) = w.track(0);
    env.mock_all_auths();
    assert_eq!(client.coin_it(&w.user, &a0, &s0, &None), (sac0, pool0));
    assert_root_auths(env, &[(&w.user, "coin_it"), (&w.admin, "coin_it")]);

    // The owner can update and hand over again; the old owner then loses authority.
    sign_only(
        env,
        &cold,
        &factory,
        "update",
        update_args.clone().into_val(env),
    );
    client.update(&None, &None, &None);
    let cold2 = Address::generate(env);
    sign_only(
        env,
        &cold,
        &factory,
        "propose_owner",
        (cold2.clone(),).into_val(env),
    );
    client.propose_owner(&cold2);
    assert_eq!(
        events_of(env, &factory),
        [OwnerProposed {
            pending_owner: cold2.clone(),
            proposed_by: cold.clone(),
        }
        .to_xdr(env, &factory)]
    );
    // A pending proposal changes nothing until accepted.
    sign_only(
        env,
        &cold2,
        &factory,
        "upgrade",
        (w.comet_wasm.clone(),).into_val(env),
    );
    assert_denied(env, client.try_upgrade(&w.comet_wasm), &cold);
    sign_only(env, &cold2, &factory, "accept_owner", no_args());
    client.accept_owner();
    assert_eq!(
        events_of(env, &factory),
        [OwnerAccepted {
            owner: cold2.clone(),
            previous_owner: Some(cold.clone()),
        }
        .to_xdr(env, &factory)]
    );
    sign_only(
        env,
        &cold,
        &factory,
        "upgrade",
        (w.comet_wasm.clone(),).into_val(env),
    );
    assert_denied(env, client.try_upgrade(&w.comet_wasm), &cold2);

    // The owner can upgrade (here to the uploaded Comet Wasm, only to exercise the call).
    sign_only(
        env,
        &cold2,
        &factory,
        "upgrade",
        (w.comet_wasm.clone(),).into_val(env),
    );
    client.upgrade(&w.comet_wasm);
    assert_eq!(
        events_of(env, &factory),
        [Upgraded {
            wasm_hash: w.comet_wasm.clone(),
        }
        .to_xdr(env, &factory)]
    );
    assert_eq!(executable_hash(&factory), hex32(COMET_WASM_HASH));
}

/// Rotating the hot admin while no owner is set pins the owner to the authorizing admin,
/// so the new hot key never inherits upgrade authority.
#[test]
fn test_admin_rotation_pins_owner() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory_wasm();
    let factory = client.address.clone();
    let new_hot = Address::generate(env);

    // Updates that do not rotate the admin (or "rotate" it to itself) leave the owner unset.
    client.update(&None, &None, &None);
    client.update(&Some(w.admin.clone()), &None, &None);
    assert_eq!(client.get_config().owner, None);

    sign_only(
        env,
        &w.admin,
        &factory,
        "update",
        (Some(new_hot.clone()), None::<BytesN<32>>, None::<Address>).into_val(env),
    );
    client.update(&Some(new_hot.clone()), &None, &None);
    let events = events_of(env, &factory);
    assert_eq!(
        client.get_config(),
        Config {
            admin: new_hot.clone(),
            owner: Some(w.admin.clone()),
            pending_owner: None,
            comet_wasm: w.comet_wasm.clone(),
            base_asset: w.kale.clone(),
        }
    );
    assert_eq!(
        events,
        [ConfigUpdated {
            admin: new_hot.clone(),
            owner: Some(w.admin.clone()),
            pending_owner: None,
            comet_wasm: w.comet_wasm.clone(),
            base_asset: w.kale.clone(),
        }
        .to_xdr(env, &factory)]
    );

    // The new hot key cannot update, upgrade or propose an owner.
    let cold = Address::generate(env);
    let update_args = (None::<Address>, None::<BytesN<32>>, None::<Address>);
    sign_only(env, &new_hot, &factory, "update", update_args.into_val(env));
    assert_denied(env, client.try_update(&None, &None, &None), &w.admin);
    sign_only(
        env,
        &new_hot,
        &factory,
        "upgrade",
        (w.comet_wasm.clone(),).into_val(env),
    );
    assert_denied(env, client.try_upgrade(&w.comet_wasm), &w.admin);
    sign_only(
        env,
        &new_hot,
        &factory,
        "propose_owner",
        (cold.clone(),).into_val(env),
    );
    assert_denied(env, client.try_propose_owner(&cold), &w.admin);

    // The pinned owner (previous admin) still can, including the hand-over to a cold owner.
    sign_only(
        env,
        &w.admin,
        &factory,
        "propose_owner",
        (cold.clone(),).into_val(env),
    );
    client.propose_owner(&cold);
    sign_only(env, &cold, &factory, "accept_owner", Vec::new(env));
    client.accept_owner();
    assert_eq!(
        events_of(env, &factory),
        [OwnerAccepted {
            owner: cold.clone(),
            previous_owner: Some(w.admin.clone()),
        }
        .to_xdr(env, &factory)]
    );

    // The new admin is the co-signer for coins, but it is not the SAC administrator of
    // assets issued by the old admin, so those coins fail early.
    let (a0, s0, sac0, _) = w.track(0);
    env.mock_all_auths();
    assert_eq!(
        expect_err(client.try_coin_it(&w.user, &a0, &s0, &None)),
        sdk_error(Error::SacAdminMismatch)
    );
    assert!(sac0.executable().is_none());
}

/// `Unauthorized`: no key ever holds the admin role together with the owner or the pending
/// owner role.
#[test]
fn test_role_split_guards() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();
    let factory = client.address.clone();
    let unauthorized = sdk_error(Error::Unauthorized);

    // Proposing the admin as owner (no owner yet).
    assert_eq!(expect_err(client.try_propose_owner(&w.admin)), unauthorized);

    // Making the pending owner the admin. Nothing changes; no owner is pinned either.
    let p = Address::generate(env);
    client.propose_owner(&p);
    let proposed = client.get_config();
    assert_eq!(
        (proposed.owner.clone(), proposed.pending_owner.clone()),
        (None, Some(p.clone()))
    );
    assert_eq!(
        expect_err(client.try_update(&Some(p.clone()), &None, &None)),
        unauthorized
    );
    assert_eq!(client.get_config(), proposed);

    // A rotation to an unrelated key pins the owner and keeps the proposal: a cold-key
    // proposal is never dropped silently.
    let hot = Address::generate(env);
    client.update(&Some(hot.clone()), &None, &None);
    let config = client.get_config();
    assert_eq!(
        (config.admin, config.owner, config.pending_owner),
        (hot.clone(), Some(w.admin.clone()), Some(p.clone()))
    );

    // With an owner set: proposing the admin, making the owner the admin, or making the
    // pending owner the admin.
    assert_eq!(expect_err(client.try_propose_owner(&hot)), unauthorized);
    assert_eq!(
        expect_err(client.try_update(&Some(w.admin.clone()), &None, &None)),
        unauthorized
    );
    assert_eq!(
        expect_err(client.try_update(&Some(p.clone()), &None, &None)),
        unauthorized
    );
    assert_eq!(client.get_config().admin, hot);

    // States that only v1 code can write (an admin rotation while rolled back), written
    // here directly; see the rollback tests for the real round trips.
    let set_admin = |admin: &Address| {
        env.as_contract(&factory, || {
            env.storage()
                .instance()
                .set(&Symbol::new(env, "admin"), admin)
        })
    };
    // The pending owner is the admin: it cannot accept.
    set_admin(&p);
    assert_eq!(expect_err(client.try_accept_owner()), unauthorized);
    // The owner is the admin: no upgrade, and no update that leaves it so.
    set_admin(&w.admin);
    assert_eq!(expect_err(client.try_upgrade(&w.comet_wasm)), unauthorized);
    assert_eq!(
        expect_err(client.try_update(&None, &None, &None)),
        unauthorized
    );
    assert_eq!(
        expect_err(client.try_update(
            &Some(w.admin.clone()),
            &Some(BytesN::from_array(env, &[7; 32])),
            &None
        )),
        unauthorized
    );
    // Rotating the admin away separates the roles; the owner can update again.
    client.update(&Some(hot.clone()), &None, &None);
    client.update(&None, &None, &None);
    let config = client.get_config();
    assert_eq!(
        (config.admin, config.owner, config.pending_owner),
        (hot, Some(w.admin.clone()), Some(p))
    );
}

/// Review finding 2 regression: a key that served as admin can never accept an ownership
/// proposal made before or during that time.
///
/// Under CON-2 the sequence `propose(K) -> rotate_admin(K) -> rotate_admin(other) -> K
/// accepts` stops at the second step, so K is never the admin while proposed. Only v1 code,
/// while rolled back, can make a pending owner the admin; rotating it out then voids the
/// proposal and the last step fails.
#[test]
fn test_retired_admin_cannot_accept_old_proposal() {
    let unauthorized = sdk_error(Error::Unauthorized);
    let no_pending = sdk_error(Error::NoPendingOwner);

    // 1. propose(K) then rotate_admin(K): rejected, nothing changes. An unrelated rotation
    //    keeps the proposal, and K, never an admin, can still accept it.
    {
        let w = World::new(false);
        let env = &w.env;
        let client = w.register_factory_wasm();
        let k = Address::generate(env);
        let other = Address::generate(env);
        client.propose_owner(&k);
        let proposed = client.get_config();
        assert_eq!(
            expect_err(client.try_update(&Some(k.clone()), &None, &None)),
            unauthorized
        );
        assert_eq!(client.get_config(), proposed);
        client.update(&Some(other.clone()), &None, &None);
        sign_only(env, &k, &client.address, "accept_owner", Vec::new(env));
        client.accept_owner();
        let config = client.get_config();
        assert_eq!(
            (config.admin, config.owner, config.pending_owner),
            (other, Some(k), None)
        );
    }

    // 2. rotate_admin(K) then propose(K): rejected. After K is retired, it has nothing to
    //    accept.
    {
        let w = World::new(false);
        let env = &w.env;
        let client = w.register_factory_wasm();
        let k = Address::generate(env);
        let other = Address::generate(env);
        client.update(&Some(k.clone()), &None, &None); // pins the issuer as owner
        assert_eq!(expect_err(client.try_propose_owner(&k)), unauthorized);
        client.update(&Some(other.clone()), &None, &None);
        sign_only(env, &k, &client.address, "accept_owner", Vec::new(env));
        assert_eq!(expect_err(client.try_accept_owner()), no_pending);
        let config = client.get_config();
        assert_eq!(
            (config.admin, config.owner, config.pending_owner),
            (other, Some(w.admin.clone()), None)
        );
    }

    // 3. Through a v1 rollback: propose(K), roll back (which voids the proposal), v1 makes
    //    K the admin, re-upgrade. K has nothing to accept, as the admin or after the owner
    //    retires it. (The full round trip, with and without an owner, is covered by
    //    `test_rollback_clears_pending_owner`.)
    {
        let w = World::new(false);
        let env = &w.env;
        let (client, new_hash, v1_hash) = w.con2_over_v1();
        let factory = client.address.clone();
        let cold = Address::generate(env);
        client.propose_owner(&cold);
        client.accept_owner();
        let k = Address::generate(env);
        client.propose_owner(&k); // propose(K), by the cold owner
        client.upgrade(&v1_hash); // roll back (owner and admin sign)
        assert_eq!(executable_hash(&factory), hex32(SMOL_V1_WASM_HASH));
        client.update(&Some(k.clone()), &None, &None); // v1: rotate_admin(K)
        sign_only(
            env,
            &k,
            &factory,
            "upgrade",
            (new_hash.clone(),).into_val(env),
        );
        client.upgrade(&new_hash); // re-upgrade, signed by the v1 admin K
        env.mock_all_auths();
        let config = client.get_config();
        assert_eq!(
            (config.admin, config.owner, config.pending_owner),
            (k.clone(), Some(cold.clone()), None)
        );
        sign_only(env, &k, &factory, "accept_owner", Vec::new(env));
        assert_eq!(expect_err(client.try_accept_owner()), no_pending);

        // The owner retires K: rotate_admin(issuer). K still has nothing to accept.
        sign_only(
            env,
            &cold,
            &factory,
            "update",
            (Some(w.admin.clone()), None::<BytesN<32>>, None::<Address>).into_val(env),
        );
        client.update(&Some(w.admin.clone()), &None, &None);
        sign_only(env, &k, &factory, "accept_owner", Vec::new(env));
        assert_eq!(expect_err(client.try_accept_owner()), no_pending);
        let config = client.get_config();
        assert_eq!(
            (config.admin, config.owner, config.pending_owner),
            (w.admin.clone(), Some(cold), None)
        );
    }

    // 4. Defense in depth: `admin == pending_owner` cannot come from a v1 rollback any more,
    //    but if other code ever left it so (simulated here by writing the raw key), K cannot
    //    accept while it is the admin, and rotating it away voids the proposal.
    {
        let w = World::new(false);
        let env = &w.env;
        let client = w.register_factory_wasm();
        let factory = client.address.clone();
        let cold = Address::generate(env);
        client.propose_owner(&cold);
        client.accept_owner();
        let k = Address::generate(env);
        client.propose_owner(&k);
        env.as_contract(&factory, || {
            env.storage().instance().set(&Symbol::new(env, "admin"), &k);
        });
        let config = client.get_config();
        assert_eq!(
            (config.admin, config.owner, config.pending_owner),
            (k.clone(), Some(cold.clone()), Some(k.clone()))
        );
        sign_only(env, &k, &factory, "accept_owner", Vec::new(env));
        assert_eq!(expect_err(client.try_accept_owner()), unauthorized);

        sign_only(
            env,
            &cold,
            &factory,
            "update",
            (Some(w.admin.clone()), None::<BytesN<32>>, None::<Address>).into_val(env),
        );
        client.update(&Some(w.admin.clone()), &None, &None);
        assert_eq!(
            events_of(env, &factory),
            [ConfigUpdated {
                admin: w.admin.clone(),
                owner: Some(cold.clone()),
                pending_owner: None,
                comet_wasm: w.comet_wasm.clone(),
                base_asset: w.kale.clone(),
            }
            .to_xdr(env, &factory)]
        );
        sign_only(env, &k, &factory, "accept_owner", Vec::new(env));
        assert_eq!(expect_err(client.try_accept_owner()), no_pending);
    }
}

/// Review finding 2 (pass 2): v1 cannot see `pending_owner`, so a nominee could serve as
/// the v1 admin, be retired there, and accept its old proposal after a re-upgrade. Built
/// Wasm round trip, with and without an owner: propose(K) -> rollback to v1 (the proposal
/// is removed, nothing else changes, only `Upgraded` is emitted) -> v1 rotates the admin to
/// K and retires K -> re-upgrade to CON-2 -> K's `accept_owner` fails with `NoPendingOwner`.
/// A fresh proposal still works.
#[test]
fn test_rollback_clears_pending_owner() {
    let no_pending = sdk_error(Error::NoPendingOwner);
    let update_args = |env: &Env, a: &Address| {
        (Some(a.clone()), None::<BytesN<32>>, None::<Address>).into_val(env)
    };
    let sorted = |mut v: StdVec<(StdVec<u8>, StdVec<u8>)>| {
        v.sort();
        v
    };

    for with_owner in [true, false] {
        let w = World::new(false);
        let env = &w.env;
        let (client, new_hash, v1_hash) = w.con2_over_v1();
        let factory = client.address.clone();
        let owner = with_owner.then(|| {
            let cold = Address::generate(env);
            client.propose_owner(&cold);
            client.accept_owner();
            cold
        });
        // The key that authorizes `propose_owner`: the owner, or the admin while unset.
        let proposer = owner.clone().unwrap_or_else(|| w.admin.clone());

        // propose(K).
        let k = Address::generate(env);
        sign_only(
            env,
            &proposer,
            &factory,
            "propose_owner",
            (k.clone(),).into_val(env),
        );
        client.propose_owner(&k);
        env.mock_all_auths();
        let config = client.get_config();
        assert_eq!(
            (config.admin, config.owner.clone(), config.pending_owner),
            (w.admin.clone(), owner.clone(), Some(k.clone()))
        );

        // Roll back to v1. The proposal is removed in the same transaction; every other
        // instance entry is byte-identical and `Upgraded` is the only event.
        let pending_key = raw_symbol_storage(env, &[("pending_owner", k.to_val())]);
        let before = sorted(instance_storage(env, &factory));
        assert!(before.contains(&pending_key[0]));
        let expected: StdVec<_> = before
            .iter()
            .filter(|(key, _)| *key != pending_key[0].0)
            .cloned()
            .collect();
        assert_eq!(expected.len(), before.len() - 1);
        client.upgrade(&v1_hash);
        match &owner {
            Some(cold) => {
                assert_root_auths(env, &[(cold, "upgrade"), (&w.admin, "upgrade")]);
            }
            None => assert_root_auths(env, &[(&w.admin, "upgrade")]),
        }
        assert_eq!(
            events_of(env, &factory),
            [Upgraded {
                wasm_hash: v1_hash.clone(),
            }
            .to_xdr(env, &factory)]
        );
        assert_eq!(executable_hash(&factory), hex32(SMOL_V1_WASM_HASH));
        assert_eq!(sorted(instance_storage(env, &factory)), expected);

        // On v1: the admin rotates itself to K, then K is retired (back to the issuer).
        sign_only(env, &w.admin, &factory, "update", update_args(env, &k));
        client.update(&Some(k.clone()), &None, &None);
        sign_only(env, &k, &factory, "update", update_args(env, &w.admin));
        client.update(&Some(w.admin.clone()), &None, &None);
        // v1 changed only `admin`, and has set it back: storage is as right after rollback.
        assert_eq!(sorted(instance_storage(env, &factory)), expected);

        // Re-upgrade to CON-2 (v1 rules: the admin signs). No proposal survives.
        sign_only(
            env,
            &w.admin,
            &factory,
            "upgrade",
            (new_hash.clone(),).into_val(env),
        );
        client.upgrade(&new_hash);
        assert_eq!(executable_hash(&factory), new_hash.to_array());
        let config = client.get_config();
        assert_eq!(
            (
                config.admin.clone(),
                config.owner.clone(),
                config.pending_owner.clone()
            ),
            (w.admin.clone(), owner.clone(), None)
        );

        // K attempts accept_owner: it fails with NoPendingOwner, and nothing changes.
        sign_only(env, &k, &factory, "accept_owner", Vec::new(env));
        assert_eq!(expect_err(client.try_accept_owner()), no_pending);
        assert_eq!(client.get_config(), config);

        // A fresh proposal, authorized by the owner (or the admin while unset), works.
        sign_only(
            env,
            &proposer,
            &factory,
            "propose_owner",
            (k.clone(),).into_val(env),
        );
        client.propose_owner(&k);
        sign_only(env, &k, &factory, "accept_owner", Vec::new(env));
        client.accept_owner();
        assert_eq!(
            events_of(env, &factory),
            [OwnerAccepted {
                owner: k.clone(),
                previous_owner: owner.clone(),
            }
            .to_xdr(env, &factory)]
        );
        let config = client.get_config();
        assert_eq!(
            (config.admin, config.owner, config.pending_owner),
            (w.admin.clone(), Some(k), None)
        );
    }
}

#[test]
fn test_no_pending_owner() {
    let w = World::new(false);
    let client = w.register_factory();
    assert_eq!(
        expect_err(client.try_accept_owner()),
        sdk_error(Error::NoPendingOwner)
    );
}

#[test]
fn test_not_initialized() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();
    let factory = client.address.clone();
    let (a0, s0, sac0, pool0) = w.track(0);
    client.coin_it(&w.user, &a0, &s0, &None);
    let (a1, s1, _, _) = w.track(1);
    let cold = Address::generate(env);
    client.propose_owner(&cold);

    let missing = sdk_error(Error::NotInitialized);
    let pools = vec![env, pool0];
    let sacs = vec![env, sac0];

    for key in ["admin", "comet_wasm", "base_asset"] {
        let saved: Val = env.as_contract(&factory, || {
            let k = Symbol::new(env, key);
            let v: Val = env.storage().instance().get(&k).unwrap();
            env.storage().instance().remove(&k);
            v
        });

        assert_eq!(expect_err(client.try_get_config()), missing, "{key}");
        assert_eq!(
            expect_err(client.try_coin_it(&w.user, &a1, &s1, &None)),
            missing,
            "{key}"
        );
        assert_eq!(
            expect_err(client.try_coin_batch(
                &w.user,
                &vec![env, a1.clone()],
                &vec![env, s1.clone()],
                &none_fees(env, 1)
            )),
            missing,
            "{key}"
        );
        match key {
            "admin" => {
                for res in [
                    client.try_update(&None, &None, &None),
                    client.try_upgrade(&w.comet_wasm),
                    client.try_accept_owner(),
                ] {
                    assert_eq!(expect_err(res), missing);
                }
                assert_eq!(expect_err(client.try_propose_owner(&cold)), missing);
                assert_eq!(
                    expect_err(client.try_coin_them(
                        &w.user,
                        &vec![env, a1.clone()],
                        &vec![env, s1.clone()],
                        &none_fees(env, 1)
                    )),
                    missing
                );
            }
            "base_asset" => {
                assert_eq!(
                    expect_err(client.try_swap_them_in(&w.user, &pools, &sacs, &SWAP_IN, &None)),
                    missing
                );
                assert_eq!(
                    expect_err(client.try_swap_them_in_v2(
                        &w.user,
                        &pools,
                        &sacs,
                        &SWAP_IN,
                        &vec![env, 0],
                        &None
                    )),
                    missing
                );
                assert_eq!(expect_err(client.try_update(&None, &None, &None)), missing);
            }
            _ => {
                assert_eq!(expect_err(client.try_update(&None, &None, &None)), missing);
            }
        }

        env.as_contract(&factory, || {
            env.storage().instance().set(&Symbol::new(env, key), &saved)
        });
    }

    // Restored, everything works again.
    client.coin_it(&w.user, &a1, &s1, &None);
    client.accept_owner();
}

// ---------------------------------------------------------------------------
// SAC admin guard and the mint marker
// ---------------------------------------------------------------------------

#[test]
fn test_sac_admin_mismatch() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();
    let factory = client.address.clone();
    let mismatch = sdk_error(Error::SacAdminMismatch);

    // An asset that the admin did not issue: its SAC administrator is the other issuer.
    let foreign = foreign_asset_bytes(env);
    assert_eq!(
        expect_err(client.try_coin_it(&w.user, &foreign, &salt(env, 1), &None)),
        mismatch
    );

    // A pre-deployed SAC whose administrator was changed away from the issuer.
    let (a0, s0, sac0, _) = w.track(0);
    assert_eq!(deploy_sac(env, track_asset(GOLDEN[0].0, &w.admin)), sac0);
    token::StellarAssetClient::new(env, &sac0).set_admin(&Address::generate(env));
    assert_eq!(
        expect_err(client.try_coin_it(&w.user, &a0, &s0, &None)),
        mismatch
    );
    for input_order in [false, true] {
        let (a, s, f) = (
            vec![env, a0.clone()],
            vec![env, s0.clone()],
            none_fees(env, 1),
        );
        let res = if input_order {
            client.try_coin_batch(&w.user, &a, &s, &f)
        } else {
            client.try_coin_them(&w.user, &a, &s, &f)
        };
        assert_eq!(expect_err(res), mismatch);
    }

    // Nothing minted, charged or marked.
    assert_eq!(w.kale_balance(&w.user), USER_KALE);
    assert_eq!(token::Client::new(env, &sac0).balance(&w.user), 0);
    assert!(!has_marker(env, &factory, &sac0));
}

#[test]
fn test_mint_marker() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();
    let factory = client.address.clone();
    let (a0, s0, sac0, pool0) = w.track(0);

    // Deploying a SAC is permissionless; a pre-deployed, unminted SAC must stay coinable.
    assert_eq!(deploy_sac(env, track_asset(GOLDEN[0].0, &w.admin)), sac0);
    assert!(!has_marker(env, &factory, &sac0));
    assert_eq!(
        client.coin_it(&w.user, &a0, &s0, &None),
        (sac0.clone(), pool0.clone())
    );
    assert_eq!(
        events_of(env, &factory),
        [Coined {
            sac: sac0.clone(),
            user: w.user.clone(),
            pool: pool0.clone(),
        }
        .to_xdr(env, &factory)]
    );

    // The marker is the persistent entry Vec[Symbol("coined"), Address(sac)] -> true, at the
    // maximum TTL.
    let raw_key = LedgerKey::ContractData(LedgerKeyContractData {
        contract: ScAddress::from(&factory),
        key: ScVal::Vec(Some(ScVec(
            [
                ScVal::Symbol(ScSymbol("coined".try_into().unwrap())),
                ScVal::Address(ScAddress::from(&sac0)),
            ]
            .to_vec()
            .try_into()
            .unwrap(),
        ))),
        durability: ContractDataDurability::Persistent,
    });
    let (entry, live_until) = env
        .host()
        .get_ledger_entry(&Rc::new(raw_key))
        .unwrap()
        .unwrap();
    let LedgerEntryData::ContractData(data) = &entry.data else {
        panic!("not contract data");
    };
    assert_eq!(data.val, ScVal::Bool(true));
    assert_eq!(live_until.unwrap() - env.ledger().sequence(), MAX_TTL);
    assert_eq!(marker_ttl(env, &factory, &sac0), MAX_TTL);

    // A second coin of the same SAC fails through every coin entrypoint, with any salt and
    // for any user.
    let other_user = Address::generate(env);
    w.fund(&other_user, 10 * MINT_FEE);
    for (user, s) in [
        (&w.user, s0.clone()),
        (&w.user, salt(env, 9)),
        (&other_user, salt(env, 10)),
    ] {
        let one = |v: Bytes| vec![env, v];
        assert_eq!(
            expect_err(client.try_coin_it(user, &a0, &s, &None)),
            sdk_error(Error::AlreadyCoined)
        );
        assert_eq!(
            expect_err(client.try_coin_them(
                user,
                &one(a0.clone()),
                &vec![env, s.clone()],
                &none_fees(env, 1)
            )),
            sdk_error(Error::AlreadyCoined)
        );
        assert_eq!(
            expect_err(client.try_coin_batch(
                user,
                &one(a0.clone()),
                &vec![env, s.clone()],
                &none_fees(env, 1)
            )),
            sdk_error(Error::AlreadyCoined)
        );
    }
    assert_eq!(w.kale_balance(&w.user), USER_KALE - MINT_FEE);
    assert_eq!(w.kale_balance(&other_user), 10 * MINT_FEE);
    assert_eq!(token::Client::new(env, &sac0).balance(&w.user), COIN_AMOUNT);
    assert_eq!(token::Client::new(env, &sac0).balance(&other_user), 0);

    // A marker set by the batch entrypoints blocks coin_it too.
    let (a1, s1, sac1, pool1) = w.track(1);
    assert_eq!(
        client.coin_batch(
            &w.user,
            &vec![env, a1.clone()],
            &vec![env, s1],
            &none_fees(env, 1)
        ),
        vec![env, (sac1.clone(), pool1)]
    );
    assert!(has_marker(env, &factory, &sac1));
    assert_eq!(
        expect_err(client.try_coin_it(&w.user, &a1, &salt(env, 11), &None)),
        sdk_error(Error::AlreadyCoined)
    );
}

/// A failing item rolls back the whole batch, markers included.
#[test]
fn test_batch_failure_rolls_back_markers() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();
    let factory = client.address.clone();
    let (a0, s0, sac0, pool0) = w.track(0);
    let (a1, s1, sac1, pool1) = w.track(1);

    let batch = |input_order: bool, a: Vec<Bytes>, s: Vec<BytesN<32>>| {
        let f = none_fees(env, a.len());
        if input_order {
            client.try_coin_batch(&w.user, &a, &s, &f)
        } else {
            client.try_coin_them(&w.user, &a, &s, &f)
        }
    };

    for input_order in [true, false] {
        // The same SAC twice: the third item fails AlreadyCoined against the first.
        assert_eq!(
            expect_err(batch(
                input_order,
                vec![env, a0.clone(), a1.clone(), a0.clone()],
                vec![env, s0.clone(), s1.clone(), salt(env, 9)]
            )),
            sdk_error(Error::AlreadyCoined)
        );
        // A foreign asset last: SacAdminMismatch after two successful items.
        assert_eq!(
            expect_err(batch(
                input_order,
                vec![env, a0.clone(), a1.clone(), foreign_asset_bytes(env)],
                vec![env, s0.clone(), s1.clone(), salt(env, 9)]
            )),
            sdk_error(Error::SacAdminMismatch)
        );
    }

    // Nothing persisted: no markers, SACs, pools, mints or fees.
    for sac in [&sac0, &sac1] {
        assert!(!has_marker(env, &factory, sac));
        assert!(sac.executable().is_none());
    }
    assert!(!pool0.exists() && !pool1.exists());
    assert_eq!(w.kale_balance(&w.user), USER_KALE);

    // The corrected batch succeeds, in input order, and marks both SACs.
    assert_eq!(
        client.coin_batch(
            &w.user,
            &vec![env, a0, a1],
            &vec![env, s0, s1],
            &none_fees(env, 2)
        ),
        vec![env, (sac0.clone(), pool0), (sac1.clone(), pool1)]
    );
    assert!(has_marker(env, &factory, &sac0) && has_marker(env, &factory, &sac1));
}

// ---------------------------------------------------------------------------
// TTL
// ---------------------------------------------------------------------------

/// Each of the nine state-changing entrypoints extends the instance TTL to the maximum.
#[test]
fn test_ttl_extension_per_entrypoint() {
    let entrypoints = [
        "update",
        "upgrade",
        "propose_owner",
        "accept_owner",
        "coin_it",
        "coin_them",
        "coin_batch",
        "swap_them_in",
        "swap_them_in_v2",
    ];
    for entrypoint in entrypoints {
        let w = World::new(false);
        let env = &w.env;
        let client = w.register_factory();
        let factory = client.address.clone();
        let cold = Address::generate(env);
        let (a0, s0, sac0, pool0) = w.track(0);
        let (a1, s1, _, _) = w.track(1);

        // Prerequisites, then age the instance past the 30-day window.
        match entrypoint {
            "accept_owner" => client.propose_owner(&cold),
            "swap_them_in" | "swap_them_in_v2" => {
                client.coin_it(&w.user, &a0, &s0, &None);
            }
            _ => {}
        }
        advance(env, TTL_BUMP_WINDOW + DAY_IN_LEDGERS);
        assert!(instance_ttl(env, &factory) < MAX_TTL - TTL_BUMP_WINDOW);

        let pools = vec![env, pool0];
        let sacs = vec![env, sac0];
        let one = vec![env, a1];
        let one_salt = vec![env, s1.clone()];
        match entrypoint {
            "update" => client.update(&None, &None, &None),
            "upgrade" => client.upgrade(&w.comet_wasm),
            "propose_owner" => client.propose_owner(&cold),
            "accept_owner" => client.accept_owner(),
            "coin_it" => {
                client.coin_it(&w.user, &one.get(0).unwrap(), &s1, &None);
            }
            "coin_them" => {
                client.coin_them(&w.user, &one, &one_salt, &none_fees(env, 1));
            }
            "coin_batch" => {
                client.coin_batch(&w.user, &one, &one_salt, &none_fees(env, 1));
            }
            "swap_them_in" => client.swap_them_in(&w.user, &pools, &sacs, &SWAP_IN, &None),
            "swap_them_in_v2" => {
                client.swap_them_in_v2(&w.user, &pools, &sacs, &SWAP_IN, &vec![env, 0], &None);
            }
            _ => unreachable!(),
        }
        assert_eq!(instance_ttl(env, &factory), MAX_TTL, "{entrypoint}");
    }
}

#[test]
fn test_ttl_threshold_and_markers() {
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory();
    let factory = client.address.clone();

    let max_ttl = env.as_contract(&factory, || env.storage().max_ttl());
    assert_eq!(max_ttl, MAX_TTL);

    // A fresh instance has the minimum persistent TTL; a read-only view does not extend it.
    assert_eq!(instance_ttl(env, &factory), MAINNET_MIN_PERSISTENT_TTL - 1);
    client.get_config();
    assert_eq!(instance_ttl(env, &factory), MAINNET_MIN_PERSISTENT_TTL - 1);

    client.update(&None, &None, &None);
    assert_eq!(instance_ttl(env, &factory), MAX_TTL);

    // Within the 30-day window nothing is extended (no rent on every call)...
    advance(env, TTL_BUMP_WINDOW - DAY_IN_LEDGERS);
    client.update(&None, &None, &None);
    assert_eq!(
        instance_ttl(env, &factory),
        MAX_TTL - (TTL_BUMP_WINDOW - DAY_IN_LEDGERS)
    );
    // ... past it, the instance goes back to the maximum.
    advance(env, 2 * DAY_IN_LEDGERS);
    client.update(&None, &None, &None);
    assert_eq!(instance_ttl(env, &factory), MAX_TTL);

    // Markers are extended to the maximum when written. They are independent entries: the
    // instance extension does not touch them, so an idle marker ages and eventually needs a
    // restore (see README).
    let (a0, s0, sac0, _) = w.track(0);
    client.coin_it(&w.user, &a0, &s0, &None);
    assert_eq!(marker_ttl(env, &factory, &sac0), MAX_TTL);
    advance(env, TTL_BUMP_WINDOW + DAY_IN_LEDGERS);
    client.update(&None, &None, &None);
    assert_eq!(instance_ttl(env, &factory), MAX_TTL);
    assert_eq!(
        marker_ttl(env, &factory, &sac0),
        MAX_TTL - TTL_BUMP_WINDOW - DAY_IN_LEDGERS
    );
}

// ---------------------------------------------------------------------------
// Live v1 -> CON-2 upgrade, and rollback
// ---------------------------------------------------------------------------

/// Populated upgrade: live v1 Wasm with mainnet constructor arguments mints, is upgraded
/// to the freshly built Wasm, and must then behave exactly like a v1 instance that was
/// never upgraded (same stored keys/values, same coin_it/coin_them/swap_them_in results
/// and balances).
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
    let expected = raw_symbol_storage(
        &up.env,
        &[
            ("admin", up.admin.to_val()),
            ("base_asset", up.kale.to_val()),
            ("comet_wasm", up.comet_wasm.to_val()),
        ],
    );
    assert_eq!(before, expected);

    // Upgrade to the new build (admin-authorized).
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

/// Live v1 -> CON-2 upgrade with the new features: config view, markers, new entrypoints,
/// owner hand-off, and TTL of the new code.
#[test]
fn test_v1_upgrade_con2() {
    let new_wasm = built_wasm();
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory_v1();
    let factory = client.address.clone();

    // v1 mints golden track 0.
    let (a0, s0, sac0, pool0) = w.track(0);
    assert_eq!(
        client.coin_it(&w.user, &a0, &s0, &None),
        (sac0.clone(), pool0)
    );
    let v1_storage = instance_storage(env, &factory);

    // The admin alone upgrades (no owner: v1 semantics).
    let new_hash = env.deployer().upload_contract_wasm(new_wasm.as_slice());
    sign_only(
        env,
        &w.admin,
        &factory,
        "upgrade",
        (new_hash.clone(),).into_val(env),
    );
    client.upgrade(&new_hash);
    env.mock_all_auths();
    assert_eq!(executable_hash(&factory), new_hash.to_array());

    // The raw-Symbol v1 values read back unchanged.
    assert_eq!(instance_storage(env, &factory), v1_storage);
    assert_eq!(
        client.get_config(),
        Config {
            admin: w.admin.clone(),
            owner: None,
            pending_owner: None,
            comet_wasm: w.comet_wasm.clone(),
            base_asset: w.kale.clone(),
        }
    );

    // coin_it gives the golden pair; the new code extends its instance and its own code.
    let (a1, s1, sac1, pool1) = w.track(1);
    assert_eq!(
        client.coin_it(&w.user, &a1, &s1, &None),
        (sac1.clone(), pool1.clone())
    );
    assert_eq!(instance_ttl(env, &factory), MAX_TTL);
    assert_eq!(env.deployer().get_contract_code_ttl(&factory), MAX_TTL);
    assert_eq!(code_ttl_by_hash(env, &new_hash), MAX_TTL);

    // coin_batch keeps input order; coin_them keeps the v1 reverse order.
    let (a2, s2, sac2, pool2) = w.track(2);
    let (a3, s3, sac3, pool3) = w.track(3);
    assert_eq!(
        client.coin_batch(
            &w.user,
            &vec![env, a3, a2],
            &vec![env, s3, s2],
            &none_fees(env, 2)
        ),
        vec![env, (sac3.clone(), pool3), (sac2.clone(), pool2.clone())]
    );
    let (a4, s4, sac4, pool4) = w.track(4);
    let extra = asset12_bytes(env, counter_to_ascii(5), &w.admin);
    let extra_sac = env
        .deployer()
        .with_stellar_asset(extra.clone())
        .deployed_address();
    let extra_pool = env
        .deployer()
        .with_address(factory.clone(), salt(env, 5))
        .deployed_address();
    assert_eq!(
        client.coin_them(
            &w.user,
            &vec![env, a4, extra],
            &vec![env, s4, salt(env, 5)],
            &none_fees(env, 2)
        ),
        vec![env, (extra_sac, extra_pool), (sac4.clone(), pool4)]
    );

    // Markers exist for every SAC minted by the new code. The SAC minted under v1 has none:
    // that is the documented gap that WF-0's off-chain guard covers.
    for sac in [&sac1, &sac2, &sac3, &sac4] {
        assert!(has_marker(env, &factory, sac));
    }
    assert!(!has_marker(env, &factory, &sac0));
    assert_eq!(
        expect_err(client.try_coin_it(&w.user, &a1, &salt(env, 21), &None)),
        sdk_error(Error::AlreadyCoined)
    );
    assert!(
        client
            .try_coin_it(&w.user, &a0, &salt(env, 22), &None)
            .is_ok()
    );
    assert!(has_marker(env, &factory, &sac0));
    assert_eq!(
        expect_err(client.try_coin_it(&w.user, &a0, &salt(env, 23), &None)),
        sdk_error(Error::AlreadyCoined)
    );

    // swap_them_in_v2 enforces per-leg minimums and returns (amount_out, price).
    let buyer = Address::generate(env);
    w.fund(&buyer, 10 * MINT_FEE);
    let pools = vec![env, pool1, pool2];
    let sacs = vec![env, sac1.clone(), sac2.clone()];
    assert_eq!(
        expect_err(client.try_swap_them_in_v2(
            &buyer,
            &pools,
            &sacs,
            &SWAP_IN,
            &vec![env, 1, i128::MAX],
            &None
        )),
        SdkError::from_contract_error(COMET_ERR_LIMIT_OUT)
    );
    let results = client.swap_them_in_v2(&buyer, &pools, &sacs, &SWAP_IN, &vec![env, 1, 1], &None);
    assert_eq!(results.len(), 2);
    for (i, sac) in [&sac1, &sac2].into_iter().enumerate() {
        let (amount_out, price) = results.get(i as u32).unwrap();
        assert_eq!(token::Client::new(env, sac).balance(&buyer), amount_out);
        assert!(amount_out > 0 && price > 0);
    }

    // Owner hand-off locks the admin out of update / upgrade / propose_owner.
    let cold = Address::generate(env);
    sign_only(
        env,
        &w.admin,
        &factory,
        "propose_owner",
        (cold.clone(),).into_val(env),
    );
    client.propose_owner(&cold);
    sign_only(env, &cold, &factory, "accept_owner", Vec::new(env));
    client.accept_owner();
    let update_args = (None::<Address>, None::<BytesN<32>>, None::<Address>);
    sign_only(
        env,
        &w.admin,
        &factory,
        "update",
        update_args.clone().into_val(env),
    );
    assert_denied(env, client.try_update(&None, &None, &None), &cold);
    sign_only(
        env,
        &w.admin,
        &factory,
        "upgrade",
        (new_hash.clone(),).into_val(env),
    );
    assert_denied(env, client.try_upgrade(&new_hash), &cold);
    sign_only(
        env,
        &w.admin,
        &factory,
        "propose_owner",
        (w.user.clone(),).into_val(env),
    );
    assert_denied(env, client.try_propose_owner(&w.user), &cold);
    sign_only(env, &cold, &factory, "update", update_args.into_val(env));
    client.update(&None, &None, &None);
    sign_only(
        env,
        &cold,
        &factory,
        "upgrade",
        (new_hash.clone(),).into_val(env),
    );
    client.upgrade(&new_hash);
    assert_eq!(
        events_of(env, &factory),
        [Upgraded {
            wasm_hash: new_hash.clone(),
        }
        .to_xdr(env, &factory)]
    );

    // Instance storage: the three v1 entries unchanged, plus the owner.
    assert_eq!(
        instance_storage(env, &factory),
        raw_symbol_storage(
            env,
            &[
                ("admin", w.admin.to_val()),
                ("base_asset", w.kale.to_val()),
                ("comet_wasm", w.comet_wasm.to_val()),
                ("owner", cold.to_val()),
            ]
        )
    );
}

/// On the upgraded live instance, rotating the admin before any owner exists pins the
/// owner to the old admin; the new hot key gets no upgrade authority.
#[test]
fn test_v1_upgrade_admin_rotation_pins_owner() {
    let new_wasm = built_wasm();
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory_v1();
    let factory = client.address.clone();
    let new_hash = env.deployer().upload_contract_wasm(new_wasm.as_slice());
    client.upgrade(&new_hash);

    let new_hot = Address::generate(env);
    sign_only(
        env,
        &w.admin,
        &factory,
        "update",
        (Some(new_hot.clone()), None::<BytesN<32>>, None::<Address>).into_val(env),
    );
    client.update(&Some(new_hot.clone()), &None, &None);
    let config = client.get_config();
    assert_eq!(
        (config.admin, config.owner),
        (new_hot.clone(), Some(w.admin.clone()))
    );

    sign_only(
        env,
        &new_hot,
        &factory,
        "upgrade",
        (new_hash.clone(),).into_val(env),
    );
    assert_denied(env, client.try_upgrade(&new_hash), &w.admin);
    let cold = Address::generate(env);
    sign_only(
        env,
        &new_hot,
        &factory,
        "propose_owner",
        (cold.clone(),).into_val(env),
    );
    assert_denied(env, client.try_propose_owner(&cold), &w.admin);

    sign_only(
        env,
        &w.admin,
        &factory,
        "propose_owner",
        (cold.clone(),).into_val(env),
    );
    client.propose_owner(&cold);
    sign_only(env, &cold, &factory, "accept_owner", Vec::new(env));
    client.accept_owner();
    sign_only(
        env,
        &w.admin,
        &factory,
        "upgrade",
        (new_hash.clone(),).into_val(env),
    );
    assert_denied(env, client.try_upgrade(&new_hash), &cold);
    sign_only(
        env,
        &cold,
        &factory,
        "upgrade",
        (new_hash.clone(),).into_val(env),
    );
    client.upgrade(&new_hash);
}

/// Rollback: CON-2 -> live v1 Wasm, authorized by the owner and the admin. v1 reads the
/// same storage (the new keys are inert), and re-upgrading restores the owner role and the
/// markers.
#[test]
fn test_rollback_to_v1() {
    let new_wasm = built_wasm();
    let w = World::new(false);
    let env = &w.env;
    let client = w.register_factory_v1();
    let factory = client.address.clone();
    let v1_hash = BytesN::from_array(env, &hex32(SMOL_V1_WASM_HASH));
    let v1_storage = instance_storage(env, &factory);

    let new_hash = env.deployer().upload_contract_wasm(new_wasm.as_slice());
    client.upgrade(&new_hash);
    let cold = Address::generate(env);
    client.propose_owner(&cold);
    sign_only(env, &cold, &factory, "accept_owner", Vec::new(env));
    client.accept_owner();
    env.mock_all_auths();
    let (a0, s0, sac0, pool0) = w.track(0);
    assert_eq!(
        client.coin_it(&w.user, &a0, &s0, &None),
        (sac0.clone(), pool0)
    );
    assert!(has_marker(env, &factory, &sac0));

    // Rolling back to v1 needs the owner and the admin. v1 makes the admin the only upgrade
    // authority, so the rollback itself proves that the admin key can still sign.
    sign_only(
        env,
        &w.admin,
        &factory,
        "upgrade",
        (v1_hash.clone(),).into_val(env),
    );
    assert_denied(env, client.try_upgrade(&v1_hash), &cold);
    sign_only(
        env,
        &cold,
        &factory,
        "upgrade",
        (v1_hash.clone(),).into_val(env),
    );
    assert_denied(env, client.try_upgrade(&v1_hash), &w.admin);
    assert_eq!(executable_hash(&factory), new_hash.to_array());
    env.mock_all_auths();
    client.upgrade(&v1_hash);
    assert_root_auths(env, &[(&cold, "upgrade"), (&w.admin, "upgrade")]);
    assert_eq!(executable_hash(&factory), hex32(SMOL_V1_WASM_HASH));

    // Storage compatibility: the v1 entries are unchanged and the owner entry is inert.
    let mut with_owner = v1_storage.clone();
    with_owner.extend(raw_symbol_storage(env, &[("owner", cold.to_val())]));
    with_owner.sort();
    let mut now = instance_storage(env, &factory);
    now.sort();
    assert_eq!(now, with_owner);

    // v1 runs on the same storage: golden coin_it and coin_them.
    let (a1, s1, sac1, pool1) = w.track(1);
    assert_eq!(
        client.coin_it(&w.user, &a1, &s1, &None),
        (sac1.clone(), pool1)
    );
    let (a2, s2, sac2, pool2) = w.track(2);
    let (a3, s3, sac3, pool3) = w.track(3);
    assert_eq!(
        client.coin_them(
            &w.user,
            &vec![env, a2, a3],
            &vec![env, s2, s3],
            &none_fees(env, 2)
        ),
        vec![env, (sac3, pool3), (sac2, pool2)]
    );

    // Documented rollback caveats: v1 ignores the marker (re-coin succeeds) and gives
    // upgrade authority back to the hot admin; the owner entry has no effect.
    assert!(
        client
            .try_coin_it(&w.user, &a0, &salt(env, 30), &None)
            .is_ok()
    );
    assert!(!has_marker(env, &factory, &sac1));
    sign_only(
        env,
        &cold,
        &factory,
        "upgrade",
        (new_hash.clone(),).into_val(env),
    );
    assert_denied(env, client.try_upgrade(&new_hash), &w.admin);

    // Re-upgrade (v1 rules: the admin signs). The owner role and the markers take effect
    // again.
    sign_only(
        env,
        &w.admin,
        &factory,
        "upgrade",
        (new_hash.clone(),).into_val(env),
    );
    client.upgrade(&new_hash);
    env.mock_all_auths();
    assert_eq!(executable_hash(&factory), new_hash.to_array());
    assert_eq!(client.get_config().owner, Some(cold.clone()));
    assert_eq!(
        expect_err(client.try_coin_it(&w.user, &a0, &salt(env, 31), &None)),
        sdk_error(Error::AlreadyCoined)
    );
    sign_only(
        env,
        &w.admin,
        &factory,
        "upgrade",
        (new_hash.clone(),).into_val(env),
    );
    assert_denied(env, client.try_upgrade(&new_hash), &cold);
}

/// Review finding 3: v1 -> CON-2 -> rollback to v1 -> v1 rotates the admin to the retained
/// CON-2 owner -> re-upgrade to CON-2. One key then holds both roles. CON-2 refuses
/// `upgrade` and any `update` that keeps it so, but never locks the owner out: it can rotate
/// the admin away (A), or hand the owner role to a new cold key (B).
#[test]
fn test_rollback_changed_admin_round_trip() {
    let unauthorized = sdk_error(Error::Unauthorized);
    let update_args = |env: &Env, a: &Address| {
        (Some(a.clone()), None::<BytesN<32>>, None::<Address>).into_val(env)
    };

    // A. The admin was rotated to the retained cold owner. Recovery: the owner rotates the
    //    admin back to the issuer.
    {
        let w = World::new(false);
        let env = &w.env;
        let (client, new_hash, v1_hash) = w.con2_over_v1();
        let factory = client.address.clone();
        let cold = Address::generate(env);
        client.propose_owner(&cold);
        client.accept_owner();
        client.upgrade(&v1_hash); // owner and admin sign
        assert_eq!(executable_hash(&factory), hex32(SMOL_V1_WASM_HASH));

        // v1 has no role checks: its admin rotates itself to the retained owner, which then
        // re-upgrades as the v1 admin.
        sign_only(env, &w.admin, &factory, "update", update_args(env, &cold));
        client.update(&Some(cold.clone()), &None, &None);
        sign_only(
            env,
            &cold,
            &factory,
            "upgrade",
            (new_hash.clone(),).into_val(env),
        );
        client.upgrade(&new_hash);
        env.mock_all_auths();
        assert_eq!(executable_hash(&factory), new_hash.to_array());
        let collapsed = client.get_config();
        assert_eq!(
            (collapsed.admin.clone(), collapsed.owner.clone()),
            (cold.clone(), Some(cold.clone()))
        );

        // Authorized by that key, every privileged call that keeps the roles collapsed fails
        // with the contract error, and nothing changes.
        assert_eq!(expect_err(client.try_upgrade(&new_hash)), unauthorized);
        assert_eq!(expect_err(client.try_upgrade(&v1_hash)), unauthorized);
        assert_eq!(
            expect_err(client.try_update(&None, &None, &None)),
            unauthorized
        );
        assert_eq!(
            expect_err(client.try_update(&None, &Some(BytesN::from_array(env, &[7; 32])), &None)),
            unauthorized
        );
        assert_eq!(
            expect_err(client.try_update(&Some(cold.clone()), &None, &None)),
            unauthorized
        );
        assert_eq!(expect_err(client.try_propose_owner(&cold)), unauthorized);
        assert_eq!(client.get_config(), collapsed);
        assert_eq!(executable_hash(&factory), new_hash.to_array());
        // Mints are not role-gated; here they fail only because the v1 rotation made a key
        // other than the issuer the admin.
        let (a0, s0, sac0, pool0) = w.track(0);
        assert_eq!(
            expect_err(client.try_coin_it(&w.user, &a0, &s0, &None)),
            sdk_error(Error::SacAdminMismatch)
        );

        // Recovery: the owner alone rotates the admin back to the issuer.
        sign_only(env, &cold, &factory, "update", update_args(env, &w.admin));
        client.update(&Some(w.admin.clone()), &None, &None);
        assert_eq!(
            events_of(env, &factory),
            [ConfigUpdated {
                admin: w.admin.clone(),
                owner: Some(cold.clone()),
                pending_owner: None,
                comet_wasm: w.comet_wasm.clone(),
                base_asset: w.kale.clone(),
            }
            .to_xdr(env, &factory)]
        );

        // Separated again: the issuer mints but cannot upgrade; the owner can.
        env.mock_all_auths();
        assert_eq!(client.coin_it(&w.user, &a0, &s0, &None), (sac0, pool0));
        sign_only(
            env,
            &w.admin,
            &factory,
            "upgrade",
            (new_hash.clone(),).into_val(env),
        );
        assert_denied(env, client.try_upgrade(&new_hash), &cold);
        sign_only(
            env,
            &cold,
            &factory,
            "upgrade",
            (new_hash.clone(),).into_val(env),
        );
        client.upgrade(&new_hash);
        assert_eq!(
            events_of(env, &factory),
            [Upgraded {
                wasm_hash: new_hash.clone(),
            }
            .to_xdr(env, &factory)]
        );
    }

    // B. A rotation pinned the issuer as owner. While rolled back, the hot admin was rotated
    //    back to the issuer. Mints keep working; recovery hands the owner role to a new cold
    //    key, because the issuer has to stay the admin.
    {
        let w = World::new(false);
        let env = &w.env;
        let (client, new_hash, v1_hash) = w.con2_over_v1();
        let factory = client.address.clone();
        let hot = Address::generate(env);
        client.update(&Some(hot.clone()), &None, &None); // pins the issuer as owner
        client.upgrade(&v1_hash); // owner (issuer) and admin (hot) sign
        assert_root_auths(env, &[(&w.admin, "upgrade"), (&hot, "upgrade")]);
        sign_only(env, &hot, &factory, "update", update_args(env, &w.admin));
        client.update(&Some(w.admin.clone()), &None, &None); // v1
        sign_only(
            env,
            &w.admin,
            &factory,
            "upgrade",
            (new_hash.clone(),).into_val(env),
        );
        client.upgrade(&new_hash); // v1 admin (issuer) re-upgrades
        env.mock_all_auths();
        let config = client.get_config();
        assert_eq!(
            (config.admin, config.owner),
            (w.admin.clone(), Some(w.admin.clone()))
        );
        assert_eq!(expect_err(client.try_upgrade(&new_hash)), unauthorized);
        assert_eq!(
            expect_err(client.try_update(&None, &None, &None)),
            unauthorized
        );

        // Mints keep working: the issuer is still the admin.
        let (a0, s0, sac0, pool0) = w.track(0);
        assert_eq!(client.coin_it(&w.user, &a0, &s0, &None), (sac0, pool0));

        // Recovery: the issuer proposes a cold owner, which accepts.
        let cold = Address::generate(env);
        sign_only(
            env,
            &w.admin,
            &factory,
            "propose_owner",
            (cold.clone(),).into_val(env),
        );
        client.propose_owner(&cold);
        sign_only(env, &cold, &factory, "accept_owner", Vec::new(env));
        client.accept_owner();
        assert_eq!(
            events_of(env, &factory),
            [OwnerAccepted {
                owner: cold.clone(),
                previous_owner: Some(w.admin.clone()),
            }
            .to_xdr(env, &factory)]
        );
        let config = client.get_config();
        assert_eq!(
            (config.admin, config.owner, config.pending_owner),
            (w.admin.clone(), Some(cold.clone()), None)
        );
        sign_only(
            env,
            &w.admin,
            &factory,
            "upgrade",
            (new_hash.clone(),).into_val(env),
        );
        assert_denied(env, client.try_upgrade(&new_hash), &cold);
        sign_only(
            env,
            &cold,
            &factory,
            "upgrade",
            (new_hash.clone(),).into_val(env),
        );
        client.upgrade(&new_hash);
    }
}

// ---------------------------------------------------------------------------
// Resource limits
// ---------------------------------------------------------------------------

/// The frontend builds `coin_them` with up to 5 songs and `swap_them_in` with up to 9
/// (`smol-fe/src/hooks/useMixtapeMinting.ts`, `useMixtapePurchase.ts`). Those batches must
/// stay within mainnet per-invocation limits on the built Wasm, through the old and the new
/// entrypoints, and cost about the same as live v1. The mint marker adds exactly one
/// ledger entry per coin; measuring each swap leg's delivery adds none.
#[test]
fn test_fe_batch_sizes_fit_mainnet_limits() {
    const COINS: u32 = 5;
    const SWAPS: u32 = 9;

    let new_wasm = built_wasm();
    let measure = |wasm: &[u8], new_api: bool| -> (InvocationResources, InvocationResources) {
        let w = World::new(false);
        let env = &w.env;
        let client = w.register_factory_from(wasm);

        let mut assets = Vec::new(env);
        let mut salts = Vec::new(env);
        for i in 0..COINS {
            assets.push_back(asset12_bytes(
                env,
                counter_to_ascii(100 + i as u64),
                &w.admin,
            ));
            salts.push_back(salt(env, 100 + i as u8));
        }
        let fees = none_fees(env, COINS);
        if new_api {
            client.coin_batch(&w.user, &assets, &salts, &fees);
        } else {
            client.coin_them(&w.user, &assets, &salts, &fees);
        }
        let coin = env.cost_estimate().resources();

        let mut pools = Vec::new(env);
        let mut sacs = Vec::new(env);
        let mut mins = Vec::new(env);
        for i in 0..SWAPS {
            let asset = asset12_bytes(env, counter_to_ascii(200 + i as u64), &w.admin);
            let (sac, pool) = client.coin_it(&w.user, &asset, &salt(env, 200 + i as u8), &None);
            pools.push_back(pool);
            sacs.push_back(sac);
            mins.push_back(1);
        }
        let buyer = Address::generate(env);
        w.fund(&buyer, 100 * MINT_FEE);
        let per_song = 33_0000000; // 33 KALE, as the frontend spends per song
        if new_api {
            client.swap_them_in_v2(&buyer, &pools, &sacs, &per_song, &mins, &None);
        } else {
            client.swap_them_in(&buyer, &pools, &sacs, &per_song, &None);
        }
        let swap = env.cost_estimate().resources();
        (coin, swap)
    };

    let (v1_coin, v1_swap) = measure(SMOL_V1_WASM, false);
    let (old_coin, old_swap) = measure(&new_wasm, false);
    let (new_coin, new_swap) = measure(&new_wasm, true);

    let limits = InvocationResourceLimits::mainnet();
    let rows = [
        ("v1 coin_them x5", &v1_coin),
        ("con2 coin_them x5", &old_coin),
        ("con2 coin_batch x5", &new_coin),
        ("v1 swap_them_in x9", &v1_swap),
        ("con2 swap_them_in x9", &old_swap),
        ("con2 swap_them_in_v2 x9", &new_swap),
    ];
    for (label, r) in rows {
        std::println!(
            "{label:24} instructions={} mem_bytes={} read_entries={} write_entries={} write_bytes={} events_bytes={}",
            r.instructions,
            r.mem_bytes,
            r.memory_read_entries,
            r.write_entries,
            r.write_bytes,
            r.contract_events_size_bytes
        );
        assert!(r.instructions <= limits.instructions, "{label}");
        assert!(r.mem_bytes <= limits.mem_bytes, "{label}");
        assert!(r.memory_read_entries <= limits.ledger_entries, "{label}");
        assert!(r.write_entries <= limits.write_entries, "{label}");
        assert!(r.write_bytes <= limits.write_bytes, "{label}");
        assert!(
            r.contract_events_size_bytes <= limits.contract_events_size_bytes,
            "{label}"
        );
    }

    // One marker per coin; swaps touch no new entries. The swap legs' SAC check and
    // before/after balance reads only touch entries the pool's transfer already uses.
    for con2 in [&old_coin, &new_coin] {
        assert_eq!(con2.write_entries, v1_coin.write_entries + COINS);
        assert_eq!(
            con2.memory_read_entries,
            v1_coin.memory_read_entries + COINS
        );
    }
    for con2 in [&old_swap, &new_swap] {
        assert_eq!(con2.write_entries, v1_swap.write_entries);
        assert_eq!(con2.memory_read_entries, v1_swap.memory_read_entries);
    }
    // At most 10% more CPU than live v1.
    for (con2, v1) in [
        (&old_coin, &v1_coin),
        (&new_coin, &v1_coin),
        (&old_swap, &v1_swap),
        (&new_swap, &v1_swap),
    ] {
        assert!(con2.instructions * 10 <= v1.instructions * 11);
    }
}
