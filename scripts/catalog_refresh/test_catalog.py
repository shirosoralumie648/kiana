"""Offline contract tests for weekly review, packaging and conditional R2 publication."""
import contextlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from catalog import Catalog, DEFAULT_DATA, epoch, iso, sha
from publish import MANIFEST, checked, openssl, package, publish
from sources import collect, load, official, pricing
import tool
from tool import verify_release

HERE = Path(__file__).parent


class MemoryStore:
    def __init__(self):
        self.rows = {}
        self.written = []
        self.fail_on = None

    def current(self):
        if body := self.rows.get(MANIFEST):
            return body, sha(body)
        return None

    def put(self, path, condition=()):
        if path.name == self.fail_on:
            raise RuntimeError("interrupted")
        body = path.read_bytes()
        if path.name == MANIFEST:
            prior = self.current()
            expected = ("--if-match", prior[1]) if prior else ("--if-none-match", "*")
            if condition != expected:
                raise RuntimeError("unsafe update")
            payload = json.loads(json.loads(body)["payload"])
            for digest in [payload["sha256"], *payload["legacy"].values()]:
                if sha(self.rows[digest + ".json"]) != digest:
                    raise RuntimeError("partial snapshot")
        self.rows[path.name] = body
        self.written.append(path.name)


class CatalogTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        shutil.copytree(DEFAULT_DATA, self.root / "data")
        if (sidecar := DEFAULT_DATA.parent / "catalog-sources.json").exists():
            shutil.copy(sidecar, self.root)
        self.catalog = Catalog(self.root / "data")
        self.feeds = load(HERE / "fixtures")
        self.now = self.catalog.version + 1000

    def test_source_priority_and_route_isolation(self):
        fields, ids = collect(self.feeds, self.catalog.groups)
        data = fields["anthropic", "lumen-test-1"]
        self.assertEqual(data["contextWindow"], (200000, "official"))
        self.assertEqual(data["maxTokens"], (16384, "official"))
        self.assertIn("lumen-test-1", ids["google"])
        self.assertEqual(fields["google", "lumen-test-1"]["maxTokens"], (32768, "official"))
        self.assertEqual(fields["openrouter", "anthropic/lumen-test-1"]["cost.input"], (3, "OpenRouter"))
        self.assertTrue(self.catalog.update(self.feeds, self.now))
        catalog = Catalog(self.catalog.path)
        row = catalog.chats["openrouter", "anthropic/lumen-test-1"]
        self.assertNotIn("headers", row)
        self.assertNotIn(".invalid", row["baseUrl"])
        wire = catalog.snapshot()
        for key in (b"baseUrl", b"headers", b"apiKey", b"routing.example"):
            self.assertNotIn(key, wire)
        self.assertNotIn(b'"headers":', catalog.legacy("openrouter"))
        self.assertEqual(json.loads(wire)["version"], self.now)

    def test_refresh_is_idempotent_and_does_not_downgrade_when_an_official_source_is_missing(self):
        self.assertTrue(self.catalog.update(self.feeds, self.now))
        snap = self.catalog.snapshot()
        prior = self.catalog.origin_file.read_bytes()
        self.assertFalse(self.catalog.update(self.feeds, self.now + 1000))
        self.feeds.pop("anthropic")
        self.assertFalse(self.catalog.update(self.feeds, self.now + 2000))
        self.assertEqual(self.catalog.snapshot(), snap)
        self.assertEqual(self.catalog.origin_file.read_bytes(), prior)

    def test_a_changed_field_keeps_its_peers_original_dates(self):
        self.catalog.update(self.feeds, self.now)
        self.feeds["anthropic"]["data"][0]["max_input_tokens"] = 190000
        self.catalog.update(self.feeds, self.now + 500)
        row = json.loads(self.catalog.snapshot())["providers"]["anthropic"]["lumen-test-1"]
        self.assertEqual(row["sources"]["contextWindow"]["updatedAt"], self.now + 500)
        self.assertEqual(row["sources"]["maxTokens"]["updatedAt"], self.now)
        self.assertEqual(row["contextWindow"], 190000)
        self.assertEqual(epoch(iso(self.now + 500)), self.now + 500)

    def test_interactive_rows_are_explicit_and_limits_do_not_cross_routes(self):
        fields, _ = collect({k: v for k, v in self.feeds.items() if k != "anthropic"}, self.catalog.groups)
        self.assertEqual(fields["anthropic", "lumen-test-1"]["maxTokens"], (8192, "models.dev"))
        route = self.feeds["openrouter"]["data"][0]
        for key, output in [("x/music", ["text", "audio"]), ("x/unknown", []),
                            ("x/model:batch", ["text"]), ("x/llama-guard-4", ["text"])]:
            route["id"] = key
            route["architecture"]["output_modalities"] = output
            fields, _ = collect(self.feeds, self.catalog.groups)
            self.assertNotIn(("openrouter", key), fields)
        route["id"] = "x/request"
        route["pricing"]["request"] = "0.50"
        self.assertNotIn(("openrouter", "x/request"), collect(self.feeds, self.catalog.groups)[0])

    def test_missing_cache_prices_cannot_zero_out_existing_costs(self):
        self.assertTrue(self.catalog.update(self.feeds, self.now))
        item = self.feeds["models-dev"]["anthropic"]["models"]["lumen-test-1"]
        item["cost"]["cache_write"] = 1.25
        self.assertTrue(self.catalog.update(self.feeds, self.now + 1))
        item["cost"]["cache_write"] = 0
        self.assertFalse(self.catalog.update(self.feeds, self.now + 2))
        self.assertEqual(self.catalog.chats["anthropic", "lumen-test-1"]["cost"]["cacheWrite"], 1.25)

    def test_malformed_prices_are_not_free_and_ids_do_not_become_paths(self):
        for amount in ("-1", "bad", "inf", "NaN", True, None, "1e999999999"):
            self.assertIsNone(pricing({"prompt": amount, "completion": "1"}, True))
        self.feeds["openrouter"]["data"][0]["id"] = "../../out"
        fields, _ = collect(self.feeds, self.catalog.groups)
        self.assertNotIn(("openrouter", "../../out"), fields)

    def test_official_pagination_uses_a_fixed_origin(self):
        pages = [{"has_more": True, "last_id": "a&b", "data": [{"id": "a"}]},
                 {"has_more": False, "data": [{"id": "b"}]}]
        with patch("sources.get", side_effect=pages) as get:
            self.assertEqual(len(official("anthropic", "fake")["data"]), 2)
            self.assertEqual(get.call_args.args[0], "https://api.anthropic.com/v1/models?after_id=a%26b")

    def test_invalid_checked_in_data_is_not_published(self):
        (self.catalog.path / "openai.json").write_bytes(b"{}")
        with self.assertRaisesRegex(ValueError, "manifest"):
            Catalog(self.catalog.path)

    def test_release_pins_the_exact_reviewed_snapshot(self):
        pem = openssl("genpkey", "-algorithm", "Ed25519")
        key = openssl("pkey", "-pubout", "-outform", "DER", data=pem)[-32:].hex()
        package(self.catalog, self.root / "release", pem, key)
        raw = (self.root / "release" / MANIFEST).read_bytes()
        snapshot, version = self.catalog.snapshot(), self.catalog.version
        with patch("tool.build_opener") as opener:
            response = opener.return_value.open.return_value.__enter__.return_value
            response.read.return_value = raw
            verify_release(snapshot, version, "", "")
            for invalid in ["http://example.com", "https://user@example.com", "https://example.com/path"]:
                with self.assertRaisesRegex(ValueError, "HTTPS"):
                    verify_release(snapshot, version, invalid, key)
            opener.assert_not_called()
            origin = "https://example.com/"
            verify_release(snapshot, version, origin, key)
            opener.return_value.open.assert_called_once_with(origin + "api/models/catalog/manifest.json", timeout=30)
            for data, at in [(snapshot, version - 1), (b"changed", version)]:
                with self.assertRaisesRegex(ValueError, "differs"):
                    verify_release(data, at, origin, key)

    def test_publishing_is_skipped_only_when_nothing_is_configured(self):
        pem = openssl("genpkey", "-algorithm", "Ed25519")
        key = openssl("pkey", "-pubout", "-outform", "DER", data=pem)[-32:].hex()
        full = {"CATALOG_SIGNING_KEY": pem.decode(), "CATALOG_PUBLIC_KEY": key, "CATALOG_R2_ACCOUNT": "a" * 32,
                "AWS_ACCESS_KEY_ID": "id", "AWS_SECRET_ACCESS_KEY": "secret"}
        summary = self.root / "summary.md"

        def run(env):
            # GitHub passes a setting nobody saved as an empty string.
            env = {name: "" for name in full} | {"CATALOG_R2_BUCKET": "kiana-model-catalog",
                                                "GITHUB_STEP_SUMMARY": str(summary), "PATH": os.environ["PATH"]} | env
            printed, store = io.StringIO(), MemoryStore()
            with patch.dict(os.environ, env, clear=True), patch("tool.R2", return_value=store), \
                    patch("sys.argv", ["tool.py", "publish", "--data", str(self.catalog.path)]), \
                    contextlib.redirect_stdout(printed):
                tool.main()
            return printed.getvalue(), store

        said, store = run({})
        self.assertIn("::notice", said)
        self.assertIn("还没配置，没有发布", said)
        self.assertIn("还没配置，没有发布", summary.read_text(encoding="utf-8"))
        self.assertEqual(store.written, [])
        for name in full:
            with self.assertRaisesRegex(ValueError, "配置不全.*" + tool.SETTINGS[name]):
                run({other: value for other, value in full.items() if other != name})
        with self.assertRaisesRegex(ValueError, "does not match"):
            run(full | {"CATALOG_PUBLIC_KEY": "0" * 64})
        said, store = run(full)
        self.assertIn("Published", said)
        self.assertNotIn("::notice", said)
        self.assertEqual(store.written[-1], MANIFEST)

    def test_signed_publication_is_atomic_and_monotonic(self):
        pem = openssl("genpkey", "-algorithm", "Ed25519")
        key = openssl("pkey", "-pubout", "-outform", "DER", data=pem)[-32:].hex()
        store = MemoryStore()
        old, new = self.root / "old", self.root / "new"
        package(self.catalog, old, pem, key)
        self.assertTrue(publish(old, key, store))
        self.assertEqual(store.written[-1], MANIFEST)
        self.assertFalse(publish(old, key, store))
        previous = store.current()
        self.catalog.update(self.feeds, self.now)
        package(self.catalog, new, pem, key)
        stamp = checked((new / MANIFEST).read_bytes(), key)
        store.fail_on = stamp["sha256"] + ".json"
        with self.assertRaisesRegex(RuntimeError, "interrupted"):
            publish(new, key, store)
        self.assertEqual(previous, store.current())
        store.fail_on = None
        self.assertTrue(publish(new, key, store))
        with self.assertRaisesRegex(ValueError, "roll back"):
            publish(old, key, store)
        with self.assertRaisesRegex(ValueError, "pinned"):
            package(self.catalog, new, pem, "0" * 64)
        original = store.current()[0]
        with patch("subprocess.run", wraps=subprocess.run) as run:
            with self.assertRaises(subprocess.CalledProcessError):
                checked(original.replace(b"kiana.model-catalog.v1", b"kiana.model-catalog.v2"), key)
            self.assertTrue(run.called)


if __name__ == "__main__":
    unittest.main()
