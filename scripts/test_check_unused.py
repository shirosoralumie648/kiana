"""Regression tests for the advisory public API report."""
from pathlib import Path
import tempfile
import unittest

import report_unused


class Report(unittest.TestCase):
    def test_only_dead_product_definitions_outside_the_sdk(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'Cargo.toml').write_text('[workspace]\nmembers=["a","b","kiana-sdk"]\n')
            for name in ['a', 'b', 'kiana-sdk']:
                (root/name/'src').mkdir(parents=True)
                (root/name/'Cargo.toml').write_text(f'[package]\nname="{name}"\nversion="1.0.0"\n')
            (root/'a/src/lib.rs').write_text('''// removed() called() ignored()
pub async fn removed() {}
pub fn ignored() {}
pub unsafe fn also_removed() {}
pub fn used_as_value() {}
pub fn called() {}
pub fn from_sdk() {}
impl Handler { pub fn dispatch(&self) {} }
#[cfg(test)] mod tests { pub fn private_helper() {} }
''')
            (root/'a/src/other.rs').write_text('pub fn exported_glob() {}')
            (root/'b/src/lib.rs').write_text('use a::ignored; fn main() { a::called(); let _ = "removed()"; }')
            (root/'b/src/sdk_exports.rs').write_text('pub use a::{Handler, from_sdk as public}; pub use a::other::*;')
            (root/'b/tests').mkdir()
            (root/'b/tests/sample.rs').write_text('fn test_it() { let _ = a::used_as_value; }')
            (root/'kiana-sdk/src/lib.rs').write_text('pub fn external() {}')
            report = report_unused.scan(root)
            self.assertEqual([item['name'] for item in report['candidates']],
                             ['removed', 'ignored', 'also_removed'])
            self.assertEqual(report['candidates'][0]['line'], 2)
            self.assertTrue(report['advisory'])
