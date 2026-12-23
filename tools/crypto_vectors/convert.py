"""Writes wycheproof.txt from the JSON files of https://github.com/C2SP/wycheproof (testvectors_v1).

Usage: python3 tools/crypto_vectors/convert.py <directory with the JSON files> <commit> > wycheproof.txt
Each line is an algorithm, the expected result and the fields in hexadecimal, "-" for an empty one.
"""

import json
import pathlib
import sys

FIELDS = {
    "chacha20_poly1305": ("key", "iv", "aad", "msg", "ct", "tag"),
    "x25519": ("private", "public", "shared"),
    "ed25519": ("pk", "msg", "sig"),
    "hkdf_sha256": ("ikm", "salt", "info", "size", "okm"),
    "hmac_sha256": ("key", "msg", "tag"),
}

print("# Test vectors of Project Wycheproof, https://github.com/C2SP/wycheproof")
print(f"# commit {sys.argv[2]}, Apache License 2.0, rewritten by tools/crypto_vectors/convert.py")
for name, fields in FIELDS.items():
    data = json.loads((pathlib.Path(sys.argv[1]) / f"{name}_test.json").read_text())
    for group in data["testGroups"]:
        for test in group["tests"]:
            values = {**test, "pk": group.get("publicKey", {}).get("pk") if name == "ed25519" else ""}
            print(name, test["result"], *(str(values[f]) or "-" for f in fields))
