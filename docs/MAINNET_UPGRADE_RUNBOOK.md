# SMOL mainnet upgrade and rollback

Only the human operator runs the mainnet commands below, during an approved change
window. Keep the issuer, cold owner or multisig quorum, and fee payer available
throughout the window. Record transaction hashes, the executable hash, observed
configuration, and live-until ledgers in the change record. Use public addresses
or local identity names and keep signing material in the approved wallet or signer.

## H2 · Restore and extend before upgrading

Use Stellar CLI 30.0.1, Bash, `curl`, `jq` and `sha256sum`. Set `OPS` to a
funded mainnet fee payer separate from the SMOL issuer. Use these same RPC
options for every Stellar CLI mainnet command in this runbook.

```bash
ID=CBRNUVLGFM5OYWAGZVGU7CTMP2UJLKZCLFY2ANUCK5UGKND6BBAA5PLA
V1=1199117e0bd80b2a4863984c826c89326dff650381407f27ef5485d5f0468925
COMET=61e1fc5401a7b22418c2bd3bc5bd2c07241e4dae098c587c89f3f666aca12e37
CON2=1d896b80a7b0558e5ff02ed7356f1bfcf552307d3fad2d274b4208fee14f97c0
MAINNET=(--rpc-url https://mainnet.sorobanrpc.com --network-passphrase "Public Global Stellar Network ; September 2015")

stellar network settings "${MAINNET[@]}" --output json-formatted
```

Read `maxEntryTtl` (XDR JSON field `max_entry_ttl`) in the state archival
settings. Set `EXTEND_TO` to that value minus one, for example `3110399` if
the live setting is `3110400`. Use the live value.

Inspect each entry. The instance record includes the current executable and raw
instance storage. Verify the executable is `$V1` for a first upgrade, the stored
`comet_wasm` is `$COMET`, and `base_asset` is the expected KALE SAC. Record
`admin` and confirm it is the SMOL issuer. If a read is missing, distinguish an
archived entry from an RPC or configuration error before proceeding.

Use `getLedgerEntries` for the code TTLs. The instance read prints its
live-until ledger in the fourth CSV column.

```bash
read_code_ttls() {
  local hash key
  local -a keys=()
  for hash in "$@"; do
    key=$(printf '{"contract_code":{"hash":"%s"}}\n' "$hash" |
      stellar xdr encode --type LedgerKey --input json --output single-base64) || return
    keys+=("$key")
  done
  jq -cn --args '{jsonrpc:"2.0", id:1, method:"getLedgerEntries",
    params:{keys:$ARGS.positional}}' "${keys[@]}" |
    curl --fail --silent --show-error -H 'Content-Type: application/json' \
      --data-binary @- https://mainnet.sorobanrpc.com |
    jq -e '.result | select(.latestLedger != null) |
      {latestLedger, entries: [.entries[]? | {key, liveUntilLedgerSeq}]}'
}

stellar contract read --id "$ID" --output json "${MAINNET[@]}"
read_code_ttls "$V1" "$COMET"
```

Require one live entry per requested code hash. Each returned `key` is the
base64 ledger key for that hash.

Restore any archived entry using its matching command. Wait for each transaction
to succeed before proceeding. Re-read the entries and verify the values above
after restoring.

```bash
stellar contract restore --id "$ID" --source-account "$OPS" "${MAINNET[@]}"
stellar contract restore --wasm-hash "$V1" --source-account "$OPS" "${MAINNET[@]}"
stellar contract restore --wasm-hash "$COMET" --source-account "$OPS" "${MAINNET[@]}"
```

Extend all three entries and re-run the reads to confirm each live-until ledger
covers the change window and planned rollback window.

```bash
stellar contract extend --id "$ID" --source-account "$OPS" \
  --ledgers-to-extend "$EXTEND_TO" "${MAINNET[@]}"
stellar contract extend --wasm-hash "$V1" --source-account "$OPS" \
  --ledgers-to-extend "$EXTEND_TO" "${MAINNET[@]}"
stellar contract extend --wasm-hash "$COMET" --source-account "$OPS" \
  --ledgers-to-extend "$EXTEND_TO" "${MAINNET[@]}"
```

Schedule the next TTL check before any recorded expiry. CON-2 state-changing
calls can extend the instance and their own code. Maintain the v1 rollback
Wasm and Comet Wasm separately.

## H8 · Upgrade and immediately hand off ownership

1. Prepare the distinct cold or multisig owner address `OWNER` and verify its
   signers can authorize `accept_owner`. Set `ADMIN` to the verified stored
   issuer's identity. Verify WF-0's off-chain duplicate-mint guard is active
   for historical tracks, which have no CON-2 mint marker. Keep it active
   during upgrade and rollback.
2. Build from a clean checkout of the reviewed CON-2 commit
   `0278f869c3f91340cdb8b71eb488af10d54837d5` with Rust 1.100.0,
   `wasm32v1-none`, and Stellar CLI 30.0.1. Run from the checkout root in Bash
   with `set -euo pipefail`. Proceed only if all checks pass.

   ```bash
   WASM=target/wasm32v1-none/release/smol.wasm
   ./scripts/verify-ext-wasm.sh
   stellar contract build --locked
   printf '%s  %s\n' "$CON2" "$WASM" | sha256sum --check
   test "$(wc -c < "$WASM")" -eq 13989
   ./scripts/check-spec-parity.py --superset
   ```

   The tag build embeds `source_repo` per SEP-55 and has a different digest.
   This ceremony uses the reviewed 13,989-byte build above.

3. Upload those exact bytes with the fee payer.

   ```bash
   stellar contract upload --wasm "$WASM" --optimize=false \
     --source-account "$OPS" "${MAINNET[@]}"
   ```

   Verify the returned hash is `$CON2`. Confirm the stored admin and v1
   executable again. The admin signs the upgrade.

   ```bash
   stellar contract invoke --id "$ID" --source-account "$ADMIN" "${MAINNET[@]}" \
     --send=yes -- upgrade --wasm_hash "$CON2"
   ```

   The v1 upgrade emits no `Upgraded` event. Wait for success and confirm the
   instance executable is `$CON2`, then propose the owner immediately.

   ```bash
   stellar contract invoke --id "$ID" --source-account "$ADMIN" "${MAINNET[@]}" \
     --send=yes -- propose_owner --new_owner "$OWNER"
   ```

   Confirm `OwnerProposed` names the intended owner before accepting. The admin
   retains upgrade authority until acceptance succeeds. If the proposal names
   the wrong address, replace it immediately and verify the replacement.

4. Have the nominated owner authorize `accept_owner` immediately. For a
   funded account able to sign as transaction source, set `OWNER_SOURCE` to
   that account's signing identity.

   ```bash
   stellar contract invoke --id "$ID" --source-account "$OWNER_SOURCE" "${MAINNET[@]}" \
     --send=yes -- accept_owner
   ```

   For a multisig account or contract owner, use its approved signing flow
   and satisfy its threshold or contract authorization policy. If a separate
   account pays fees, simulate with that source, collect the owner's Soroban
   authorization for `accept_owner`, then sign the transaction envelope with
   the fee payer and submit. Use the same configured mainnet RPC and passphrase.

5. Verify `OwnerAccepted` names the cold owner. Read back the configuration,
   instance and uploaded Wasm without sending a transaction.

   ```bash
   stellar contract invoke --id "$ID" --source-account "$OPS" "${MAINNET[@]}" \
     --send=no -- get_config
   stellar contract read --id "$ID" --output json "${MAINNET[@]}"
   read_code_ttls "$CON2" "$V1" "$COMET"
   stellar contract fetch --wasm-hash "$CON2" --out-file smol-mainnet.wasm "${MAINNET[@]}"
   printf '%s  %s\n' "$CON2" smol-mainnet.wasm | sha256sum --check
   ```

   Require unchanged issuer, Comet hash and base asset, the intended owner,
   an empty `pending_owner`, and an instance executable of `$CON2`. Check the
   instance and code TTLs before reopening the change window to normal traffic.

## Emergency rollback to pinned v1

1. Read `get_config` and the instance as above. Confirm the executable is
   `$CON2` and the exact `$V1` code is live (restore and extend it using H2 if
   needed). **Prove control of the stored admin first.** Once v1 is active,
   that admin alone can upgrade or configure the factory. If the admin is
   unusable or compromised, rotate it with an authorized CON-2 `update`
   before rolling back. Keep the SAC issuer constraint in mind when rotating.
   When no owner is set, hand ownership to an available cold signer before
   retiring the admin. A rotation with no owner pins the outgoing admin as
   owner.
2. With an owner set, prepare **one** `upgrade($V1)` transaction with
   authorization from both the stored owner and stored admin. A successful
   recording simulation alone proves neither signer controls its address.
   Use the approved Soroban signing flow to obtain both authorizations before
   submitting. For example, stage the unsigned envelope with a separate fee
   payer so both roles appear as address authorization entries.

   ```bash
   stellar contract invoke --id "$ID" --source-account "$OPS" "${MAINNET[@]}" \
     --build-only -- upgrade --wasm_hash "$V1" > rollback-unsigned.xdr
   stellar tx simulate --source-account "$OPS" "${MAINNET[@]}" \
     rollback-unsigned.xdr > rollback-assembled.xdr
   ```

   Review the factory ID, v1 hash, and both address authorization trees. Have
   the owner and admin each sign their Soroban authorization for this exact
   invocation. Attach both to the same envelope, verify signed authorization
   in enforcement-mode simulation, and have the fee payer sign the final
   envelope before submitting it with
   `stellar tx send "${MAINNET[@]}" rollback-signed.xdr`.
   Transaction-envelope co-signatures alone
   cannot satisfy these two address authorizations. If no owner is set,
   CON-2 requires only the admin, who can sign as the source of an
   `invoke --send=yes` with the same `upgrade --wasm_hash "$V1"` arguments.
3. Confirm the `Upgraded` event names `$V1` and the raw instance executable
   now matches it. The switch clears `pending_owner` atomically, even when
   there is no owner. Verify it is absent with `stellar contract read --id
   "$ID" --output json "${MAINNET[@]}"`. v1 ignores retained ownership and
   mint markers. Keep the duplicate-mint guard in place.

### Before returning to CON-2

Read the raw instance storage with `stellar contract read --id "$ID"
--output json "${MAINNET[@]}"`. Inspect `admin`, retained `owner` if present,
and the absence of `pending_owner`. Confirm you control the stored admin and
any retained owner. The retained owner regains upgrade authority immediately
after the switch. If admin equals retained owner, have the current v1 admin
call `update --new_admin "$NEW_ADMIN"` before re-upgrading. Set `NEW_ADMIN`
to the approved replacement's public address and leave the other optional
arguments unset. Read back the roles and confirm control of both. Stop if
control of the retained owner cannot be proven.

Verify the exact `$CON2` code is live and have the current v1 admin sign
`upgrade --wasm_hash "$CON2"` as in H8. Verify the configuration and executable
afterward. If selecting a new owner, start a fresh `propose_owner` from the
retained owner (or admin if there is no owner), followed by the nominee's
`accept_owner`. If there is no retained owner, perform this handoff immediately.
