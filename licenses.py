#!/usr/bin/env python3
"""Writes the license of Ashlar and those of its libraries:
./licenses.py [folder of Sparkle] > file

It takes the libraries that are in the app on this system, and stops when one
of them has a license that needs a decision of the owner.
"""

import json
import os
import re
import subprocess
import sys

FREE = {
    "0BSD", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0", "CC0-1.0",
    "CDLA-Permissive-2.0", "ISC", "MIT", "MIT-0", "Unicode-3.0", "Unlicense", "Zlib",
    # Only its own files stay open: we do not change them.
    "MPL-2.0",
}
FILE = re.compile(r"(licen[cs]e|copying|notice|unlicense|copyright)", re.I)
HERE = os.path.dirname(os.path.abspath(__file__))


def run(*command):
    return subprocess.run(command, cwd=HERE, check=True, capture_output=True, text=True).stdout


def is_free(license):
    """One free name of each "OR" is sufficient, and all of an "AND" must be."""
    license = license.replace("/", " OR ")
    license = re.sub(r" WITH [\w.-]+", "", license)
    names = re.sub(r"[\w.-]+", lambda it: {"OR": "or", "AND": "and"}.get(
        it[0], str(it[0] in FREE)), license)
    return bool(re.fullmatch(r"(True|False|or|and|[() ])+", names)) and eval(names)


def main():
    host = re.search(r"host: (\S+)", run("rustc", "-vV"))[1]
    metadata = json.loads(run("cargo", "metadata", "--format-version", "1", "--locked"))
    packages = {(it["name"], it["version"]): it for it in metadata["packages"]}
    tree = run("cargo", "tree", "--locked", "-p", "ashlar-app", "-e", "normal",
               "--target", host, "--prefix", "none", "--format", "{p}")
    own = open(os.path.join(HERE, "LICENSE"), encoding="utf-8").read().strip()
    texts, problems = {}, []
    for name, version in sorted({tuple(line.split()[:2]) for line in tree.splitlines() if line}):
        package = packages[name, version.lstrip("v")]
        if not package["source"]:
            continue
        license = package["license"] or "no license"
        if not is_free(license):
            problems.append(f"{name} {version}: {license}")
        title = f"{name} {version} ({license})\n  https://crates.io/crates/{name}"
        folder = os.path.dirname(package["manifest_path"])
        files = sorted(it for it in os.listdir(folder) if FILE.match(it))
        files = [it for it in files if os.path.isfile(os.path.join(folder, it))]
        # With a choice, the short one is sufficient.
        short = [it for it in files if re.search(r"mit", it, re.I)]
        if short and re.search(r"\bMIT\b", license) and " AND " not in license:
            files = short
        found = [open(os.path.join(folder, it), encoding="utf-8", errors="replace").read().strip()
                 for it in files]
        if not found:
            # The package came without a file: these are all "MIT", or a choice of it.
            if "MIT" not in license:
                problems.append(f"{name} {version}: no file for {license}")
            people = ", ".join(re.sub(r" *<[^>]*>", "", it) for it in package["authors"])
            found = [own.replace("2026 Ashlar contributors", people or f"the {name} authors")]
        for text in found:
            texts.setdefault(text, []).append(title)
    # Sparkle is not from crates.io. Its file has the licenses of its parts too:
    # MIT, BSD-2-Clause and Zlib.
    for folder in sys.argv[1:]:
        name = os.path.basename(folder).replace("-", " ")
        text = open(os.path.join(folder, "LICENSE"), encoding="utf-8").read().strip()
        texts.setdefault(text, []).append(f"{name} (MIT)\n  https://sparkle-project.org")
    if problems:
        sys.exit("Look at these licenses first:\n" + "\n".join(problems))
    line = "\n\n" + "=" * 78 + "\n\n"
    print("Ashlar\n\n" + own, end=line)
    print("Ashlar has these libraries of other people.", end=line)
    print(line.join("\n".join(names) + "\n\n" + text for text, names in texts.items()))


if __name__ == "__main__":
    main()
