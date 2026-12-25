#!/usr/bin/env python3
"""Writes the licences of everything a Fabula program is built from, which must go with the program. A licence that is not on the list
of those we may use ends it with an error.

`scripts/licences.py > THIRD-PARTY.txt`
"""

import json
import re
import subprocess
import sys
from pathlib import Path

MAY = {"MIT", "MIT-0", "Apache-2.0", "BSD-1-Clause", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "0BSD", "Unlicense", "CC0-1.0",
       "BSL-1.0", "Unicode-3.0", "CDLA-Permissive-2.0"}


def fits(licence):
    """Whether we may use something under these terms: of `A OR B` one is enough, of `A AND B` all are needed."""
    plain = re.sub(r"\bWITH [\w.-]+", "", licence or "").replace("/", " OR ")
    asked = re.sub(r"[\w.-]+", lambda word: word[0].lower() if word[0] in ("OR", "AND") else str(word[0] in MAY), plain)
    return bool(asked.strip()) and eval(asked, {"__builtins__": {}})  # noqa: S307  only True, False, or, and, brackets


def main():
    asked = ["cargo", "metadata", "--format-version", "1", "--locked"]
    packages = json.loads(subprocess.run(asked, check=True, capture_output=True).stdout)["packages"]
    outside = sorted((one for one in packages if one["source"]), key=lambda one: (one["name"], one["version"]))
    wrong = [f"{one['name']} {one['version']}: {one['license']}" for one in outside if not fits(one["license"])]
    if wrong:
        sys.exit("not on the list of licences we may use:\n" + "\n".join(wrong))
    print("Fabula is built from the following, each under its own terms.")
    for one in outside:
        print(f"\n{'=' * 80}\n{one['name']} {one['version']} ({one['license']})\n{one['repository'] or ''}\n")
        files = [path for path in sorted(Path(one["manifest_path"]).parent.iterdir())
                 if path.is_file() and re.match(r"(?i)(licen[cs]e|copying|notice|unlicense)", path.name)]
        for path in files:
            print(path.read_text(errors="replace").strip() + "\n")


if __name__ == "__main__":
    main()
