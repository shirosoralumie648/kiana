# Offline dependency-cone freshness diagnostic

This replay uses a fixed synthetic Python fixture with direct, indirect, unrelated, deletion, manifest, cycle, and dynamic/parse-failure edits. It compares whole-tree, subject-only, and dependency-cone invalidation. A changed indirect dependency invalidates the cone. An unrelated file does not. Deletion is represented as a changed path and remains fail-closed. Manifest and dynamic dependency edits are outside the parsed cone and are therefore conservative unknowns in production integration.

Run:

```sh
python -m unittest evals/tools/test_dependency_cone_diagnostic.py
python evals/tools/dependency_cone_diagnostic.py
```

Offline replay output is recorded in `/tmp/cone.json` during triage. The cone has zero missed stale cases in the explicit graph and avoids unrelated whole-tree invalidation. Subject-only produces a missed stale case for the indirect dependency. This diagnostic does not claim Rust macro, build-script, or dynamic-loader completeness.
