"""Make the archive Kōrero downloads for one model folder, and print its sha256 and size.

    python package.py <model_dir> <id> <out_dir>

The archive holds one top folder named <id>, as Kōrero's extractor expects.
"""
import hashlib
import sys
import tarfile
from pathlib import Path

src, mid, out = Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3])
out.mkdir(parents=True, exist_ok=True)
dst = out / f"{mid}.tar.gz"
with tarfile.open(dst, "w:gz", compresslevel=6) as t:
    for f in sorted(src.iterdir()):
        if f.is_file():
            t.add(f, arcname=f"{mid}/{f.name}")
h = hashlib.sha256()
with open(dst, "rb") as f:
    for b in iter(lambda: f.read(1 << 20), b""):
        h.update(b)
size_mb = round(dst.stat().st_size / 1048576)
print(f"{dst.name} sha256={h.hexdigest()} size_mb={size_mb}")
