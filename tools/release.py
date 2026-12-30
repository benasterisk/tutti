#!/usr/bin/env python3
"""Writes dist/tutti-update.txt, the signed manifest the programs read to update
themselves (see update/src/lib.rs), and dist/SHA256SUMS.txt.

    python tools/release.py [KEYFILE]

The key file holds the private half of the publisher's key (made once with
`tutti-cli update-key FILE`); it stays out of the repository. Default:
~/.tutti/cle-de-publication.txt. Every file of the release must be in dist/, and
release-notes.txt must have a "## <version>" section (a few lines, in English).
"""
import hashlib, os, re, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DIST = os.path.join(ROOT, "dist")
version = re.search(r'^version = "(.*)"', open(os.path.join(ROOT, "Cargo.toml")).read(), re.M).group(1)
short = ".".join(version.split(".")[:2])
key = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.expanduser("~"), ".tutti", "cle-de-publication.txt")

# target (what a running program looks for) -> file of the release
ASSETS = [
    ("win:tutti.exe", "tutti.exe"),
    ("win:tutti-cli.exe", "tutti-cli.exe"),
    ("win:tutti-relais.exe", "tutti-relais.exe"),
    ("win:tutti-server.exe", "tutti-server.exe"),
    ("linux:x86_64", f"tutti-{version}-linux-x86_64.tar.gz"),
    ("mac:Tutti.app", f"Tutti-{version}-mac.zip"),
    ("mac:Tutti Relais.app", f"Tutti-Relais-{version}-mac.zip"),
    ("android", f"Tutti-{short}.apk"),
]
# Files of the release that no program fetches by itself.
OTHERS = [f"tutti_{version}_amd64.deb", f"Tutti-Relais-{version}-windows.zip"]

def sha(name):
    return hashlib.sha256(open(os.path.join(DIST, name), "rb").read()).hexdigest()

missing = [f for _, f in ASSETS if not os.path.isfile(os.path.join(DIST, f))]
only = os.environ.get("TUTTI_RELEASE_ONLY")   # for a trial: "win" keeps the Windows files only
if only:
    ASSETS = [(t, f) for t, f in ASSETS if t.startswith(only)]
elif missing:
    sys.exit("missing in dist/: " + ", ".join(missing))

body = f"tutti=1\nversion={version}\n"
for target, name in ASSETS:
    body += f"asset={target}\t{name}\t{sha(name)}\t{os.path.getsize(os.path.join(DIST, name))}\n"
# What the version brings: the lines under "## <version>" in release-notes.txt, shown by the
# programs in their updates panel and kept in the history of each computer.
notes, on = [], False
for line in open(os.path.join(ROOT, "release-notes.txt"), encoding="utf-8"):
    if line.startswith("## "):
        on = line[3:].strip() == version
    elif on and line.strip():
        notes.append(line.strip().lstrip("-").strip()[:240])
if not notes and not only:
    sys.exit(f"release-notes.txt has nothing under '## {version}'")
for note in notes[:12]:
    body += f"note={note}\n"
tmp = os.path.join(DIST, "tutti-update.body")
open(tmp, "w", encoding="utf-8", newline="\n").write(body)
cli = os.path.join(DIST, "tutti-cli.exe" if os.name == "nt" else "tutti-cli")
subprocess.run([cli, "sign", key, tmp, os.path.join(DIST, "tutti-update.txt")], check=True)
os.remove(tmp)

names = [f for _, f in ASSETS] + [f for f in OTHERS if os.path.isfile(os.path.join(DIST, f))] + ["tutti-update.txt"]
with open(os.path.join(DIST, "SHA256SUMS.txt"), "w", encoding="utf-8", newline="\n") as f:
    for name in names:
        f.write(f"{sha(name)} *{name}\n")
print(f"version {version}: {len(ASSETS)} files in the manifest, {len(names)} in SHA256SUMS.txt")
