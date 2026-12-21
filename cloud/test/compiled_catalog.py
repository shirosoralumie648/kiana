"""A fresh CLI profile, a sparse provider, and a real pseudo-terminal on loopback."""
import json
import sys
import unittest
from pathlib import Path

import test_model_catalog as catalog


class PackagedCatalog(catalog.Online):
    def start(self):
        catalog.configure(self)
        for name in ("KIANA_API_BASE_URL", "KIANA_DEFAULT_CLOUD_ORIGIN", "KIANA_CATALOG_PUBLIC_KEY"):
            self.assertNotIn(name, self.env)
        self.server.models = [{"id": "catalog-fixture"}]
        self.provider.pop("models")
        self.config.write_text(json.dumps({"providers": {"fixture": self.provider}}))
        settings = {"defaultProvider": "fixture", "defaultModel": "catalog-fixture"}
        (self.config.parent / "settings.json").write_text(json.dumps(settings))

    def test_no_shell_settings_and_no_account(self):
        window = 200000 if self.stage == "fresh" else 240000
        if self.stage != "fresh":
            header, body = self.cache.read_bytes().split(b"\n", 1)
            meta = json.loads(header)
            meta["checked_at"] = 0
            expired = json.dumps(meta).encode() + b"\n" + body
            (self.config.parent / self.cache.name).write_bytes(expired)

        def current(*args):
            # Node's execFile keeps its stdin pipe open. Pass an explicit
            # EOF so print mode does not wait for a piped user prompt.
            report = catalog.CatalogCli.invoke(
                self, *args, "--app", "agent", "-p", "/status --runtime --json", stdin=""
            )
            model = json.loads(report.stdout)["model"]
            self.assertEqual(model["contextWindow"], window)
            self.assertEqual(model["maxTokens"], 4096)
            profile = model["profile"]
            self.assertEqual(profile["origins"]["contextWindow"], "cloud")
            field = profile["publicCatalog"]["sources"]["contextWindow"]
            self.assertEqual(field["source"], "official")
            self.assertGreater(field["updatedAt"], 0)
            return profile["publicCatalog"]

        catalog_info = current()
        path, = self.config.parent.glob("model-catalog-*.cache")
        if self.stage == "invalid-signature":
            self.assertIn("签名", catalog_info["warning"])
            self.assertTrue(catalog_info["cached"])
            self.assertEqual(path.read_bytes(), expired)
        else:
            self.assertIsNone(catalog_info["warning"])
            self.assertFalse(catalog_info["cached"])
            self.cache = self.destination / path.name
            self.cache.write_bytes(path.read_bytes())
        self.assertTrue(current("--offline")["cached"])
        self.assertEqual(self.server.gets, [("/v1/models", "Bearer test-key")])
        if self.stage != "fresh":
            return
        self.launch()
        view = self.send("/model info", "云端目录")
        self.assertIn("200000", view)
        self.assertIn("官方", view)
        self.assertNotIn("test-key", view)
        self.assertFalse(self.server.posts)
        self.quit()


if __name__ == "__main__":
    script, PackagedCatalog.stage, artifact = sys.argv
    PackagedCatalog.destination = Path(artifact)
    PackagedCatalog.destination.mkdir(exist_ok=True)
    if PackagedCatalog.stage != "fresh":
        PackagedCatalog.cache, = PackagedCatalog.destination.glob("model-catalog-*.cache")
    unittest.main(argv=[script])
