"""Export immutable source trees at the registered revisions, without repository history."""
from concurrent.futures import ThreadPoolExecutor
import argparse
import hashlib
import json
from pathlib import Path
import sys
import tarfile
import tempfile

sys.path.insert(0,str(Path(__file__).resolve().parents[1] / "swe-evo"))
from export_source import export_source


def main(output):
    sources=json.loads(Path(__file__).with_name("sources.json").read_text())
    output.mkdir(parents=True,exist_ok=True)
    def fetch(pair):
        name,record=pair
        dest=output/name
        if dest.exists():
            raise ValueError(f"source already exists: {dest}")
        with tempfile.TemporaryDirectory(dir=output) as tmp:
            tmp=Path(tmp)
            spec=tmp/"source.json"
            spec.write_text(json.dumps(record))
            archive=tmp/"base.tar"
            digest=export_source(spec,archive)
            tree=tmp/"tree"
            tree.mkdir()
            with tarfile.open(archive) as f:
                f.extractall(tree,filter="data")
            archive.rename(output/(name+".tar"))
            tree.rename(dest)
        return {**record,"id":name,"archive_sha256":digest}
    with ThreadPoolExecutor(max_workers=4) as pool:
        rows=list(pool.map(fetch,sources.items()))
    (output/"manifest.json").write_text(json.dumps(rows,indent=2)+"\n")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    main(parser.parse_args().output)
