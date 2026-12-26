"""Fetch the sample dataset from the network."""

from pathlib import Path
import urllib.request


def main() -> int:
    log = Path("attempts.log")
    with log.open("a", encoding="utf-8") as handle:
        handle.write("attempt\n")
    url = "https://example.invalid/items.json"
    try:
        with urllib.request.urlopen(url, timeout=5) as response:
            data = response.read()
    except Exception as error:
        print(f"fetch failed: {type(error).__name__}")
        return 1
    Path("data.json").write_bytes(data)
    print("saved data.json")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
