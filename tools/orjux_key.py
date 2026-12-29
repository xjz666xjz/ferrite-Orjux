#!/usr/bin/env python3
"""文橘（Orjux）的 minisign 密钥：生成一次，之后用它给 .ffw 签名。

    python3 tools/orjux_key.py gen            # 写 orjux.minisign.seed / orjux.pub
    python3 tools/orjux_key.py sign FILE.ffw  # 写入 manifest.minisig
"""
import base64, hashlib, json, os, sys, zipfile
sys.path.insert(0, os.path.dirname(__file__))
import ffw  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SEED = os.path.join(ROOT, "orjux.minisign.seed")
PUB = os.path.join(ROOT, "orjux.pub")
KEY_ID = b"ORJUX027"
COMMENT = "Orjux ferrite-Orjux build"


def load_seed():
    return open(SEED, "rb").read()


def public():
    seed = load_seed()
    _, pk = ffw.ed25519_sign(seed, b"")
    return pk


def gen():
    seed = os.urandom(32)
    open(SEED, "wb").write(seed)
    pk = public()
    open(PUB, "w").write("untrusted comment: Orjux ferrite-Orjux signing key\n"
                         + base64.b64encode(b"Ed" + KEY_ID + pk).decode() + "\n")
    print("pub:", base64.b64encode(b"Ed" + KEY_ID + pk).decode())


def sign(path, comment=COMMENT):
    seed = load_seed()
    d = zipfile.ZipFile(path)
    mbytes = d.read("manifest.json")
    msg = hashlib.blake2b(mbytes, digest_size=64).digest()
    sig, _ = ffw.ed25519_sign(seed, msg)
    glob, _ = ffw.ed25519_sign(seed, sig + comment.encode())
    text = ("untrusted comment: signature from Orjux key\n"
            + base64.b64encode(b"ED" + KEY_ID + sig).decode() + "\n"
            + f"trusted comment: {comment}\n"
            + base64.b64encode(glob).decode() + "\n")
    ffw.add_sig(path, text.encode())
    print("signed:", path)


if __name__ == "__main__":
    if sys.argv[1] == "gen":
        gen()
    elif sys.argv[1] == "sign":
        sign(sys.argv[2])
