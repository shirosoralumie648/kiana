#!/usr/bin/env python3
"""Check Cargo's resolved workspace members inherit the intended lint policy."""

from pathlib import Path
import json
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
LINTS = ("unwrap_used", "dbg_macro", "todo", "undocumented_unsafe_blocks", "print_stdout")


def lint_fields(path: Path, prefix: tuple[str, ...]) -> dict[str, object]:
    source = path.read_text(encoding="utf-8")
    if source.startswith("\ufeff"):
        raise ValueError(f"{path}: remove the UTF-8 BOM before checking the manifest")
    try:
        import tomllib
    except ModuleNotFoundError:
        from check_architecture import _manifest_fields, _manifest_tables

        # The legacy lexer can mistake the last one or two quotes of a multiline
        # string for a new string, exposing text inside later metadata as keys.
        if '"' * 4 in source or "'" * 4 in source:
            raise ValueError(f"{path}: ambiguous multiline quotes require Python 3.11+")
        fields = _manifest_fields(_manifest_tables(path), prefix)
        if prefix == ("lints",):
            return {"workspace": fields == {("workspace",): "true"}}
        return {lint: "deny" for lint in LINTS if fields.get((lint,)) in ('"deny"', "'deny'")}

    data = tomllib.loads(source)
    for key in prefix:
        data = data.get(key, {})
    return data


def check(root: Path) -> list[str]:
    errors: list[str] = []
    for workspace in (root, root / "cloud", root / "ide/native"):
        manifest = workspace / "Cargo.toml"
        try:
            policy = lint_fields(manifest, ("workspace", "lints", "clippy"))
            for lint in LINTS:
                if policy.get(lint) != "deny":
                    errors.append(f"{manifest.relative_to(root)}: {lint} must be deny")
            result = subprocess.run(
                [
                    "cargo",
                    "metadata",
                    "--locked",
                    "--offline",
                    "--no-deps",
                    "--format-version",
                    "1",
                    "--manifest-path",
                    str(manifest),
                ],
                check=True,
                capture_output=True,
                text=True,
            )
            metadata = json.loads(result.stdout)
            members = set(metadata["workspace_members"])
            packages = {p["id"]: Path(p["manifest_path"]) for p in metadata["packages"]}
            if not members:
                errors.append(f"{manifest}: no workspace members found")
            for package_id in sorted(members):
                path = packages[package_id]
                lints = lint_fields(path, ("lints",))
                if lints.get("workspace") is not True or len(lints) != 1:
                    errors.append(f"{path}: expected [lints] workspace = true")
            if workspace == root:
                actual = {packages[package_id].resolve() for package_id in members}
                for path in (root / "crates").glob("*/Cargo.toml"):
                    if path.resolve() not in actual:
                        errors.append(f"{path}: first-party crate is not a workspace member")
        except (
            OSError,
            KeyError,
            ValueError,
            TypeError,
            AttributeError,
            subprocess.CalledProcessError,
        ) as error:
            detail = error.stderr if isinstance(error, subprocess.CalledProcessError) else str(error)
            errors.append(f"{manifest}: cannot verify workspace: {detail or error}")
    return errors


def main() -> int:
    errors = check(ROOT)
    for error in errors:
        print(error, file=sys.stderr)
    if not errors:
        print("Workspace lint inheritance: PASS")
    return bool(errors)


if __name__ == "__main__":
    sys.exit(main())
