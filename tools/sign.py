#!/usr/bin/env python3
"""Minisign-compatible Ed25519 signing (prehashed, "ED") for release files.

The secret is a base64 32-byte Ed25519 seed read from VOID_SIGNING_KEY.

    sign.py keygen                 print a new seed and its public key
    sign.py pubkey                 print the public key for VOID_SIGNING_KEY
    sign.py sign FILE [COMMENT]    write FILE.minisig
"""
import base64
import hashlib
import os
import sys

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


def load(seed_b64):
    seed = base64.b64decode(seed_b64)
    if len(seed) != 32:
        sys.exit("VOID_SIGNING_KEY must be 32 bytes, base64")
    return Ed25519PrivateKey.from_private_bytes(seed)


def raw_public(sk):
    return sk.public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw
    )


def key_id(pk):
    return hashlib.sha256(pk).digest()[:8]


def public_line(sk):
    pk = raw_public(sk)
    return base64.b64encode(b"Ed" + key_id(pk) + pk).decode()


def sign(sk, data, trusted):
    pk = raw_public(sk)
    kid = key_id(pk)
    sig = sk.sign(hashlib.blake2b(data, digest_size=64).digest())
    global_sig = sk.sign(sig + trusted.encode())
    return (
        f"untrusted comment: signature from void release key {kid[::-1].hex().upper()}\n"
        f"{base64.b64encode(b'ED' + kid + sig).decode()}\n"
        f"trusted comment: {trusted}\n"
        f"{base64.b64encode(global_sig).decode()}\n"
    )


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    cmd = sys.argv[1]
    if cmd == "keygen":
        sk = Ed25519PrivateKey.generate()
        seed = sk.private_bytes(
            serialization.Encoding.Raw,
            serialization.PrivateFormat.Raw,
            serialization.NoEncryption(),
        )
        print("secret:", base64.b64encode(seed).decode())
        print("public:", public_line(sk))
        return
    sk = load(os.environ["VOID_SIGNING_KEY"])
    if cmd == "pubkey":
        print(public_line(sk))
    elif cmd == "sign":
        path = sys.argv[2]
        trusted = sys.argv[3] if len(sys.argv) > 3 else os.path.basename(path)
        with open(path, "rb") as f:
            data = f.read()
        with open(path + ".minisig", "w", newline="\n") as f:
            f.write(sign(sk, data, trusted))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
