"""JSON command-line interface to persistent dependency planning."""

import argparse
import json
import sys

from networkx import BuildPlan, NetworkXException


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("store")
    parser.add_argument("operation", choices=("apply", "rollback", "snapshot", "batches"))
    args = parser.parse_args()
    try:
        request = json.load(sys.stdin)
        plan = BuildPlan(args.store)
        if args.operation == "snapshot":
            revision = request.get("revision")
            if revision is None:
                revision = plan.revision
            graph = plan.snapshot(revision)
            result = {"revision": revision, "nodes": sorted(graph), "edges": sorted(graph.edges)}
        else:
            result = getattr(plan, args.operation)(**request)
    except (TypeError, ValueError, NetworkXException) as error:
        parser.exit(1, str(error) + "\n")
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
