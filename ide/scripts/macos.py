"""Give the app and all Electron helpers a coherent private bundle identity."""

from pathlib import Path
import plistlib
import sys


def rename_bundle(app: Path) -> None:
    contents = app / "Contents"
    config = contents / "Info.plist"
    info = plistlib.loads(config.read_bytes())
    original = app.stem
    branded = original.replace("VSCodium", "Kiana IDE")
    binary = contents / "MacOS" / original
    binary.rename(binary.with_name(branded))
    info.update(CFBundleExecutable=branded, CFBundleDisplayName=branded, CFBundleName=branded)
    info["CFBundleIdentifier"] = info["CFBundleIdentifier"].replace("com.vscodium", "org.kiana.ide")
    if original == "VSCodium":
        info.pop("CFBundleIconName", None)
        info["CFBundleIconFile"] = "Kiana.icns"
        info["CFBundleURLTypes"] = [
            dict(CFBundleTypeRole="Viewer", CFBundleURLName=branded, CFBundleURLSchemes=["kiana-ide"])
        ]
        for helper in sorted((contents / "Frameworks").glob("VSCodium Helper*.app")):
            rename_bundle(helper)
    config.write_bytes(plistlib.dumps(info))
    app.rename(app.with_name(branded + ".app"))


if __name__ == "__main__":
    rename_bundle(Path(sys.argv[1]))
