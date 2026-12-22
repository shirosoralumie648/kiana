import unittest
import sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).parent))
from dependency_cone_diagnostic import Fixture, classify, run

class ConeTests(unittest.TestCase):
    def test_direct_and_indirect_stale(self):
        f=Fixture({'a':'1','b':'1','x':'1'},'a',{'a':{'b'}})
        self.assertTrue(classify(f,{'a':'2'})['cone'])
        self.assertTrue(classify(f,{'b':'2'})['cone'])
    def test_unrelated_does_not_stale_cone(self):
        f=Fixture({'a':'1','b':'1','x':'1'},'a',{'a':{'b'}})
        self.assertFalse(classify(f,{'x':'2'})['cone'])
    def test_report_cases(self):
        rows=run()
        self.assertTrue(all(r['cone_correct'] for r in rows))
        self.assertEqual({r['case'] for r in rows if r['status']=='unknown'}, {'manifest','parse_failure'})
        self.assertTrue(any(r['whole'] and not r['cone'] for r in rows))

if __name__=='__main__': unittest.main()
