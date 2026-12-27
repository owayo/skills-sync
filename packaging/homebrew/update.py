"""Update the Skills Sync cask from the latest published Apple silicon archive."""

import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

REPO = "owayo/skills-sync"
VERSION = r"[0-9]{2}\.(?:[1-9]|1[0-2])\.[1-9][0-9]{2,}"
SHA256 = r"[0-9a-f]{64}"


def archive_name(version):
    return f"skills-sync-{version}-aarch64-apple-darwin.tar.gz"


def published_version(release, expected_tag):
    tag = release["tagName"]
    if (
        release["isDraft"]
        or release["isPrerelease"]
        or not re.fullmatch("v" + VERSION, tag)
    ):
        raise ValueError(f"Not a stable Skills Sync release: {tag}")
    if expected_tag and expected_tag != tag:
        raise ValueError(f"Expected {expected_tag}, latest release is {tag}")
    return tag[1:]


def verify_archive(archive, checksums):
    with archive.open("rb") as file:
        digest = hashlib.file_digest(file, "sha256").hexdigest()
    entries = [
        line for line in checksums.splitlines() if line.endswith(f" {archive.name}")
    ]
    if not archive.stat().st_size or entries != [f"{digest}  {archive.name}"]:
        raise ValueError(f"Missing, duplicate or incorrect SHA-256 for {archive.name}")
    return digest


def update_cask(text, version, digest):
    ref = "#{version}"
    url = f"https://github.com/{REPO}/releases/download/v{ref}/{archive_name(ref)}"
    if f'  url "{url}"' not in text.splitlines():
        raise ValueError("The cask does not use the Skills Sync Apple silicon archive")
    version_line = re.compile(rf'^  version "({VERSION})"$', re.MULTILINE)
    sha_line = re.compile(rf'^  sha256 "({SHA256})"$', re.MULTILINE)
    versions = version_line.findall(text)
    hashes = sha_line.findall(text)
    if len(versions) != 1 or len(hashes) != 1:
        raise ValueError("Expected one version and SHA-256 in the Skills Sync cask")
    current = versions[0]
    if tuple(map(int, current.split("."))) > tuple(map(int, version.split("."))):
        raise ValueError(f"Refusing to downgrade Skills Sync {current} to {version}")
    if current == version and hashes[0] != digest:
        raise ValueError(f"The checksum for Skills Sync {version} has changed")
    text = version_line.sub(f'  version "{version}"', text)
    return sha_line.sub(f'  sha256 "{digest}"', text)


def main(cask, expected_tag):
    release = json.loads(
        subprocess.check_output(
            [
                "gh",
                "release",
                "view",
                "-R",
                REPO,
                "--json",
                "tagName,isDraft,isPrerelease",
            ]
        )
    )
    version = published_version(release, expected_tag)
    with TemporaryDirectory() as directory:
        archive = Path(directory) / archive_name(version)
        sums = Path(directory) / f"SHA256SUMS-{version}.txt"
        subprocess.run(
            [
                "gh",
                "release",
                "download",
                f"v{version}",
                "-R",
                REPO,
                "--dir",
                directory,
                "--pattern",
                archive.name,
                "--pattern",
                sums.name,
            ],
            check=True,
            stdout=sys.stderr,
        )
        digest = verify_archive(archive, sums.read_text(encoding="ascii"))

    before = cask.read_text(encoding="utf-8")
    after = update_cask(before, version, digest)
    if before != after:
        cask.write_text(after, encoding="utf-8", newline="\n")
    print(version)


if __name__ == "__main__":
    main(Path(sys.argv[1]), sys.argv[2])
