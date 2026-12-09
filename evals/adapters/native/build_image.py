"""Build the calibration image from locally installed, versioned CLI executables."""

import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--codex-vendor", type=Path, required=True,
                        help="Codex distribution directory containing bin/ and codex-path/")
    parser.add_argument("--claude", type=Path, required=True, help="Native Linux executable")
    parser.add_argument("--kiana", type=Path, required=True)
    parser.add_argument("--tag", default="kiana-eval-native:20261201")
    args = parser.parse_args()
    binaries = {"kiana": args.kiana, "claude": args.claude,
                "codex": args.codex_vendor / "bin/codex",
                "codex-code-mode-host": args.codex_vendor / "bin/codex-code-mode-host",
                "rg": args.codex_vendor / "codex-path/rg"}
    with tempfile.TemporaryDirectory() as temp_dir:
        build = Path(temp_dir)
        for name, source in binaries.items():
            with source.open("rb") as executable:
                if executable.read(4) != b"\x7fELF":
                    parser.error(f"{source} must be a Linux executable")
            shutil.copy2(source, build / name)
            (build / name).chmod(0o755)
        shutil.copy2(Path(__file__).with_name("Dockerfile"), build)
        subprocess.run(["docker", "build", "--network", "host", "-t", args.tag, str(build)], check=True)
    for binary in ("kiana", "codex", "claude", "git", "python3"):
        subprocess.run(["docker", "run", "--rm", "--network", "none", args.tag, binary, "--version"], check=True)


if __name__ == "__main__":
    main()
