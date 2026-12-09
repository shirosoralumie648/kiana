"""Small file-backed ledger utility. Input and output use UTF-8 JSON."""

import argparse
from pathlib import Path


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("operation", choices=("import", "export"))
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path, nargs="?")
    parser.parse_args()
    parser.exit(1, "operation has not been implemented\n")


if __name__ == "__main__":
    main()
