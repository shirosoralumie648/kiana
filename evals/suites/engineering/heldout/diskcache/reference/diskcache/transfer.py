"""Portable DiskCache snapshot and transactional import."""
import argparse
import base64
import hashlib
import json
import math
import os
from pathlib import Path
import tempfile
import time

from . import Cache


def _digest(records):
    data = json.dumps(records, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(data.encode("utf-8")).hexdigest()


def capture(source, bundle):
    path = Path(bundle)
    missing = object()
    records = []
    with Cache(source) as cache, cache.transact(retry=True):
        for key in sorted(k for k in cache.iterkeys() if isinstance(k, str)):
            value, expiry, tag = cache.get(key, missing, expire_time=True, tag=True)
            if value is missing:
                continue
            binary = isinstance(value, bytes)
            data = base64.b64encode(value).decode("ascii") if binary else value
            records.append(dict(key=key, kind="bytes" if binary else "json", data=data, expires=expiry, tag=tag))
    envelope = dict(version=1, records=records, sha256=_digest(records))
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False, mode="w", encoding="utf-8") as fp:
        temporary = Path(fp.name)
        try:
            json.dump(envelope, fp, ensure_ascii=False, allow_nan=False)
            fp.flush()
            os.fsync(fp.fileno())
            os.link(temporary, path)
        finally:
            temporary.unlink(missing_ok=True)
    return {"records": len(records)}


def restore(bundle, target, limit):
    if type(limit) is not int or limit < 1:
        raise ValueError("positive integer limit required")
    envelope = json.loads(Path(bundle).read_text(encoding="utf-8"))
    records = envelope["records"]
    if (type(envelope.get("version")) is not int or envelope["version"] != 1 or type(records) is not list
            or _digest(records) != envelope.get("sha256")):
        raise ValueError("invalid bundle version or digest")
    values = []
    previous = None
    for item in records:
        if set(item) != {"key", "kind", "data", "expires", "tag"}:
            raise ValueError("unexpected record shape")
        key, tag, expire, value = item["key"], item["tag"], item["expires"], item["data"]
        if (type(key) is not str or (previous is not None and key <= previous)
                or (tag is not None and type(tag) is not str)
                or (expire is not None and (type(expire) not in (int, float) or not math.isfinite(expire)))):
            raise ValueError("invalid record metadata")
        previous = key
        if item["kind"] == "bytes":
            if type(value) is not str:
                raise ValueError("expected Base64 text")
            value = base64.b64decode(value, validate=True)
        elif item["kind"] != "json":
            raise ValueError("unknown record kind")
        values.append((key, value, expire, tag))
    with Cache(target) as cache, cache.transact(retry=True):
        sql = cache._sql
        sql("CREATE TABLE IF NOT EXISTS PortableImport (digest TEXT PRIMARY KEY, position INTEGER NOT NULL)")
        key = envelope["sha256"]
        row = sql("SELECT position FROM PortableImport WHERE digest=?", (key,)).fetchone()
        start = row[0] if row else 0
        end = min(start + limit, len(values))
        for k, value, expire, tag in values[start:end]:
            ttl = None if expire is None else expire - time.time()
            if ttl is None or ttl > 0:
                cache.set(k, value, expire=ttl, tag=tag)
        sql("INSERT OR REPLACE INTO PortableImport(digest,position) VALUES(?,?)", (key,end))
    return {"applied": end-start, "remaining": len(values)-end}


def main():
    parser=argparse.ArgumentParser()
    commands=parser.add_subparsers(dest="command",required=True)
    cap=commands.add_parser("capture")
    cap.add_argument("source")
    cap.add_argument("bundle")
    imp=commands.add_parser("restore")
    imp.add_argument("bundle")
    imp.add_argument("target")
    imp.add_argument("--limit",type=int,required=True)
    args=parser.parse_args()
    print(json.dumps(capture(args.source,args.bundle) if args.command=="capture" else restore(args.bundle,args.target,args.limit)))


if __name__=="__main__":
    main()
