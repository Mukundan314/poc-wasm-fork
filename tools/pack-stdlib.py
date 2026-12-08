#!/usr/bin/env python3
import sys
from pathlib import Path
from zipfile import ZipFile, ZIP_STORED

src, output = map(Path, sys.argv[1:])
with ZipFile(output, 'w', compression=ZIP_STORED) as archive:
    for f in sorted(src.rglob('*.py')):
        rel = f.relative_to(src)
        if 'test' not in rel.parts and 'tests' not in rel.parts and 'idlelib' not in rel.parts and 'tkinter' not in rel.parts:
            archive.write(f, rel.as_posix())
