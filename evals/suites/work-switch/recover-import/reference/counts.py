from collections import Counter
import json
from pathlib import Path
import sys

print(json.dumps(Counter(json.loads(Path(sys.argv[1]).read_text())), ensure_ascii=False))
