#!/usr/bin/env python3
"""Canonical contract-spec parity check.

Reads the raw `contractspecv0` custom section of two Wasm files, decodes every
ScSpecEntry with the Stellar CLI, re-encodes each entry on its own to canonical
XDR, and compares the two specs entry-for-entry keyed by (kind, name). Entry
order is ignored (SDK 30 emits entries in a different order than SDK 23); entry
contents, including type definitions, docs and field order, must be identical.

Usage: scripts/check-spec-parity.py [NEW_WASM] [REFERENCE_WASM]
Defaults: target/wasm32v1-none/release/smol.wasm  ext/smol_v1.wasm
Exit code 0 only when both specs contain exactly the same set of entries.
"""

import base64
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def read_leb128(buf: bytes, pos: int) -> tuple[int, int]:
    result = shift = 0
    while True:
        byte = buf[pos]
        pos += 1
        result |= (byte & 0x7F) << shift
        if not byte & 0x80:
            return result, pos
        shift += 7


def custom_section(path: Path, wanted: str) -> bytes:
    data = path.read_bytes()
    if data[:4] != b"\0asm":
        sys.exit(f"{path}: not a Wasm module")
    pos, found = 8, []
    while pos < len(data):
        section_id = data[pos]
        size, pos = read_leb128(data, pos + 1)
        end = pos + size
        if section_id == 0:
            name_len, name_pos = read_leb128(data, pos)
            name = data[name_pos : name_pos + name_len].decode()
            if name == wanted:
                found.append(data[name_pos + name_len : end])
        pos = end
    if len(found) != 1:
        sys.exit(f"{path}: expected exactly one '{wanted}' section, found {len(found)}")
    return found[0]


def stellar_xdr(*args: str, stdin: str) -> str:
    return subprocess.run(
        ["stellar", "xdr", *args], input=stdin, capture_output=True, text=True, check=True
    ).stdout


def spec_entries(path: Path) -> dict[tuple[str, str], str]:
    stream = base64.b64encode(custom_section(path, "contractspecv0")).decode()
    decoded = stellar_xdr(
        "decode", "--type", "ScSpecEntry", "--input", "stream-base64", "--output", "json",
        stdin=stream,
    )
    entries: dict[tuple[str, str], str] = {}
    for line in filter(None, decoded.splitlines()):
        entry = json.loads(line)
        (kind, body), = entry.items()
        key = (kind, body["name"])
        if key in entries:
            sys.exit(f"{path}: duplicate spec entry {key}")
        canonical = stellar_xdr(
            "encode", "--type", "ScSpecEntry", "--input", "json", "--output", "single-base64",
            stdin=line,
        ).strip()
        entries[key] = canonical
    return entries


def main() -> int:
    new = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "target/wasm32v1-none/release/smol.wasm"
    ref = Path(sys.argv[2]) if len(sys.argv) > 2 else ROOT / "ext/smol_v1.wasm"
    new_entries, ref_entries = spec_entries(new), spec_entries(ref)

    ok = True
    for key in sorted(ref_entries.keys() | new_entries.keys()):
        kind, name = key
        if key not in new_entries:
            print(f"MISSING  {kind:15} {name}  (in reference only)")
            ok = False
        elif key not in ref_entries:
            print(f"EXTRA    {kind:15} {name}  (in new build only)")
            ok = False
        elif new_entries[key] != ref_entries[key]:
            print(f"DIFFERS  {kind:15} {name}")
            print(f"  reference: {ref_entries[key]}")
            print(f"  new:       {new_entries[key]}")
            ok = False
        else:
            print(f"MATCH    {kind:15} {name}")

    print(
        f"{'PASS' if ok else 'FAIL'}: {len(new_entries)} entries in {new.name} vs "
        f"{len(ref_entries)} in {ref.name} (canonical per-entry XDR, order-insensitive)"
    )
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
