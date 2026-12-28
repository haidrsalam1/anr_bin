"""Fetches packages of MSYS2 (ucrt64) with everything they need and unpacks them: msys2.py FOLDER PACKAGE...

The package list comes over HTTPS and has the SHA-256 of every package.
"""
import hashlib
import io
import pathlib
import re
import subprocess
import sys
import tarfile
import urllib.request

URL = "https://repo.msys2.org/mingw/ucrt64/"


def fetch(name):
    for attempt in range(4):
        try:
            with urllib.request.urlopen(URL + name, timeout=120) as answer:
                return answer.read()
        except OSError as error:
            if attempt == 3:
                raise
            print(f"{name}: {error}, trying again", file=sys.stderr)


def unpack_zst(data):
    return subprocess.run(["zstd", "-dc"], input=data, stdout=subprocess.PIPE, check=True).stdout


def packages():
    found = {}
    with tarfile.open(fileobj=io.BytesIO(unpack_zst(fetch("ucrt64.db.tar.zst")))) as index:
        for member in index:
            if member.name.endswith("/desc"):
                text = index.extractfile(member).read().decode()
                fields = {k: v.split("\n") for k, v in re.findall(r"%(\w+)%\n(.*?)\n\n", text + "\n\n", re.S)}
                for name in fields["NAME"] + [re.split("[<>=]", p)[0] for p in fields.get("PROVIDES", [])]:
                    if name == fields["NAME"][0] or name not in found:
                        found[name] = fields
    return found


def main():
    target, wanted = pathlib.Path(sys.argv[1]), sys.argv[2:]
    target.mkdir(parents=True)
    known, done = packages(), {}
    while wanted:
        fields = known[re.split("[<>=]", wanted.pop())[0]]
        name = fields["NAME"][0]
        if name in done:
            continue
        done[name] = fields["VERSION"][0]
        wanted += fields.get("DEPENDS", [])
        data = fetch(fields["FILENAME"][0])
        if hashlib.sha256(data).hexdigest() != fields["SHA256SUM"][0]:
            sys.exit(f"{name}: wrong checksum")
        with tarfile.open(fileobj=io.BytesIO(unpack_zst(data))) as archive:
            archive.extractall(target, filter="data")
    lines = "".join(f"{name} {version}\n" for name, version in sorted(done.items()))
    (target / "packages.txt").write_text(lines)
    print(lines)


main()
