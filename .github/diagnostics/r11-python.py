#!/usr/bin/env python3
"""Run one unittest with skips and empty selections treated as failures."""
import sys
import unittest
sys.path.insert(0, 'scripts')
suite = unittest.defaultTestLoader.loadTestsFromName(sys.argv[1])
if suite.countTestCases() != 1:
    sys.exit(f'Expected exactly one test, got {suite.countTestCases()}')
result = unittest.TextTestRunner(verbosity=2).run(suite)
if result.testsRun != 1 or result.skipped or not result.wasSuccessful():
    sys.exit(1)
