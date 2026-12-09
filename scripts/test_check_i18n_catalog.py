"""Exercise desktop module reachability and TSX translation checks."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import check_i18n_catalog as catalog


class DesktopReachabilityTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.write(catalog.TUI, 'messages! {\n One => ("key", "Key", "键"),\n}\n')

    def write(self, relative_path, source):
        path = self.root / relative_path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(source, encoding="utf-8")

    def write_source(self, path, source):
        self.write(f"{catalog.DESKTOP_SRC}/{path}", source)

    def run_gate(self):
        return subprocess.run(
            [sys.executable, str(Path(catalog.__file__)), "--root", str(self.root)],
            capture_output=True,
            check=False,
            encoding="utf-8",
        )

    def test_follows_app_and_test_imports_reexports_and_lazy_modules(self):
        self.write_source(
            "main.tsx",
            'import "./register";\n'
            "import /* module */ Panel from './PanelEntry.js';\n"
            'const load = () => import("./lazy.tsx");\n',
        )
        self.write_source("register.ts", "export {};")
        self.write_source("PanelEntry.tsx", 'export { Panel as default } from "./panel";')
        self.write_source("panel/index.ts", 'export { Panel } from "./Panel.tsx";')
        self.write_source("panel/Panel.tsx", 'export const Panel = () => <section />;')
        self.write_source("lazy.tsx", "export const Lazy = () => <span />;")
        self.write_source("local.test.tsx", 'import "./localFixture.ts";')
        self.write_source("localFixture.ts", "export {};")
        self.write_source("externalFixture.ts", "export {};")
        self.write("desktop/ui/tests/feature.spec.ts", 'import {\n helper,\n} from "./helpers";')
        self.write("desktop/ui/tests/helpers.ts", 'import "../src/externalFixture";')

        result = self.run_gate()

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_rejects_an_orphan_cycle_and_ignores_fake_imports(self):
        self.write_source(
            "main.tsx",
            '// import "./unused.ts";\n'
            'const example = `\nimport "./unused.ts";\n`;\n'
            'const load = (suffix: string) => import("./unused.ts" + suffix);\n'
            '/* export { UnusedPanel } from "./UnusedPanel.tsx"; */\n',
        )
        self.write_source("unused.ts", 'import "./UnusedPanel.tsx";')
        self.write_source("UnusedPanel.tsx", 'import "./unused.ts";')
        self.write("desktop/ui/tests/unreferenced-helper.ts", 'import "../src/unused.ts";')

        result = self.run_gate()

        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("desktop/ui/src/unused.ts: orphan desktop source file", result.stdout)
        self.assertIn("desktop/ui/src/UnusedPanel.tsx: orphan desktop source file", result.stdout)

    def test_reachable_tsx_checks_catalog_keys_and_translator_bindings(self):
        self.write(f"{catalog.DESKTOP}/en.json", '{"ui": {"known": "Known"}}')
        self.write(f"{catalog.DESKTOP}/zh-CN.json", '{"ui": {"known": "已知"}}')
        self.write_source("main.tsx", 'import "./Panel.tsx";\nimport "./Bare.tsx";')
        self.write_source(
            "Panel.tsx",
            'export const Panel = (props: { t: (key: string) => string }) => <section>\n'
            '  {/* props.t("ui.example") */}\n'
            '  {props.t("ui.known")}\n'
            '  {props.t("ui.missing")}\n'
            '</section>;\n',
        )
        self.write_source("Bare.tsx", 'export const Bare = () => <section>{t("ui.known")}</section>;')

        errors = catalog.check(self.root)

        self.assertEqual(len(errors), 2)
        self.assertIn("i18n call uses an unbound t", errors[0])
        self.assertIn("i18n key 'ui.missing' is missing from the desktop catalogs", errors[1])
