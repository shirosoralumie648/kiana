"""Package reviewed repository data. Upload immutable objects before the manifest."""
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

from catalog import encode, sha

PREFIX = "catalog/v1/"
MANIFEST = "manifest.json"
KIND = "kiana.model-catalog.v1"
DER_PREFIX = bytes.fromhex("302a300506032b6570032100")  # RFC 8410 Ed25519 SPKI
MAX_BYTES = 4 << 20


def openssl(*args, data=b""):
    return subprocess.run(["openssl", *args], input=data, stdout=subprocess.PIPE, check=True,
                          env={"PATH": os.environ["PATH"]}, timeout=15).stdout


def sign(payload, pem, expected_key):
    if not re.fullmatch(r"[0-9a-f]{64}", expected_key):
        raise ValueError("provide the pinned Ed25519 key as 64 lowercase hex digits")
    actual = openssl("pkey", "-pubout", "-outform", "DER", "-passin", "pass:", data=pem)
    if actual != DER_PREFIX + bytes.fromhex(expected_key):
        raise ValueError("signing key does not match the pinned catalog key")
    # OpenSSL requires a seekable input for Ed25519. Only the public payload
    # goes on disk. The PEM arrives on stdin and never appears in argv.
    with tempfile.TemporaryDirectory() as folder:
        message = Path(folder) / "payload"
        message.write_bytes(payload)
        signature = openssl("pkeyutl", "-sign", "-rawin", "-in", str(message),
                            "-inkey", "/dev/stdin", "-passin", "pass:", data=pem)
        verify(payload, signature, expected_key)
        return signature


def verify(payload, signature, public_key):
    with tempfile.TemporaryDirectory() as folder:
        message, sig, public = (Path(folder) / name for name in ("payload", "sig", "public"))
        message.write_bytes(payload)
        sig.write_bytes(signature)
        public.write_bytes(DER_PREFIX + bytes.fromhex(public_key))
        openssl("pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
                "-inkey", str(public), "-in", str(message), "-sigfile", str(sig))


def package(catalog, directory, pem, public_key):
    folder = Path(directory)
    folder.mkdir(exist_ok=True, parents=True)
    def stage(body):
        if not 0 < len(body) <= MAX_BYTES:
            raise ValueError("publication object outside client size limit")
        digest = sha(body)
        (folder / f"{digest}.json").write_bytes(body)
        return digest

    snapshot = catalog.snapshot()
    payload = encode({"kind": KIND, "schema": 1, "version": catalog.version,
                      "sha256": stage(snapshot), "bytes": len(snapshot),
                      "legacy": {p: stage(catalog.legacy(p)) for p in sorted(catalog.groups)}})
    signature = sign(payload, pem, public_key)
    envelope = encode({"payload": payload.decode(), "signature": signature.hex()})
    if len(envelope) > 16 << 10:
        raise ValueError("manifest too large")
    (folder / MANIFEST).write_bytes(envelope)


def checked(raw, public_key):
    if len(raw) > 16 << 10:
        raise ValueError("manifest too large")
    envelope = json.loads(raw)
    payload = envelope["payload"].encode()
    verify(payload, bytes.fromhex(envelope["signature"]), public_key)
    stamp = json.loads(payload)
    if stamp["kind"] != KIND or stamp["schema"] != 1:
        raise ValueError("wrong manifest domain")
    return stamp


class R2:
    def __init__(self, account, bucket):
        if not re.fullmatch("[0-9a-f]{32}", account) or not re.fullmatch(r"[a-z0-9][a-z0-9-]{1,61}[a-z0-9]", bucket):
            raise ValueError("invalid R2 configuration")
        self.endpoint = f"https://{account}.r2.cloudflarestorage.com"
        self.bucket = bucket

    def run(self, operation, *args):
        result = subprocess.run(["aws", "s3api", operation, "--endpoint-url", self.endpoint,
                                 "--bucket", self.bucket, "--output", "json", "--region", "auto",
                                 "--no-cli-pager", *args],
                                stdout=subprocess.PIPE, check=True, timeout=90)
        return json.loads(result.stdout or b"{}")

    def current(self):
        key = PREFIX + MANIFEST
        items = self.run("list-objects-v2", "--prefix", key).get("Contents", [])
        item = next((obj for obj in items if obj["Key"] == key), None)
        if item is None:
            return None
        if item["Size"] > 16 << 10:
            raise ValueError("manifest too large")
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder) / "manifest"
            response = self.run("get-object", "--key", key, "--if-match", item["ETag"], str(out))
            return out.read_bytes(), response["ETag"]

    def put(self, path, condition=()):
        self.run("put-object", "--key", PREFIX + path.name, "--body", str(path),
                 "--content-type", "application/json", *condition)


def publish(directory, public_key, store):
    folder = Path(directory)
    manifest = folder / MANIFEST
    raw = manifest.read_bytes()
    incoming = checked(raw, public_key)
    current = store.current()
    condition = ("--if-none-match", "*")
    if current:
        previous, etag = current
        existing = checked(previous, public_key)
        if previous == raw:
            return False
        if existing["version"] >= incoming["version"]:
            raise ValueError("publication would roll back or replace an existing version")
        condition = ("--if-match", etag)
    required = {incoming["sha256"], *incoming["legacy"].values()}
    for digest in sorted(required):
        if not re.fullmatch("[0-9a-f]{64}", digest):
            raise ValueError("invalid digest")
        path = folder / f"{digest}.json"
        if sha(path.read_bytes()) != digest:
            raise ValueError("staged content changed")
        store.put(path)
    store.put(manifest, condition)
    if (store.current() or (None,))[0] != raw:
        raise ValueError("manifest readback check failed")
    return True
