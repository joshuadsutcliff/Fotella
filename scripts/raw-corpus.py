#!/usr/bin/env python3
"""Build, describe, and verify Fotella's hosted RAW test corpus."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import stat
import sys
import tarfile
from typing import BinaryIO, Iterable


CORPUS_TAG = "raw-corpus-2026-11-10"
ASSET_NAME = "fotella-raw-corpus-2026-11-10.tar"
CREATED = "2026-11-10"
REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_MANIFEST = REPO_ROOT / "ci" / "raw-corpus" / "manifest.json"
SETS = {
    "cc0": {
        "licence": "CC0 1.0 Universal",
        "source": "raw.pixls.us",
        "source_url": "https://raw.pixls.us/",
    },
    "fullframe": {
        "licence": "CC0 1.0 Universal",
        "source": "raw.pixls.us",
        "source_url": "https://raw.pixls.us/",
    },
    "josh": {
        "licence": (
            "All rights reserved by Josh Sutcliff; licensed to this repository "
            "for test use"
        ),
        "source": "Josh Sutcliff",
        "source_url": None,
    },
}


class DigestWriter:
    """A write-only stream that hashes the exact bytes tarfile emits."""

    def __init__(self, output: BinaryIO | None = None) -> None:
        self.output = output
        self.digest = hashlib.sha256()
        self.size = 0

    def write(self, data: bytes) -> int:
        if self.output is not None:
            self.output.write(data)
        self.digest.update(data)
        self.size += len(data)
        return len(data)

    def flush(self) -> None:
        if self.output is not None:
            self.output.flush()

    def hexdigest(self) -> str:
        return self.digest.hexdigest()


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def corpus_files(corpus: Path) -> list[tuple[str, Path]]:
    if not corpus.is_dir():
        raise ValueError(f"corpus directory does not exist: {corpus}")
    files: list[tuple[str, Path]] = []
    for path in corpus.rglob("*"):
        if path.is_symlink():
            raise ValueError(f"corpus contains a symbolic link: {path}")
        if not path.is_file():
            continue
        if not stat.S_ISREG(path.stat().st_mode):
            raise ValueError(f"corpus contains a non-regular file: {path}")
        relative = path.relative_to(corpus).as_posix()
        set_name = relative.split("/", 1)[0]
        if set_name not in SETS or "/" not in relative:
            raise ValueError(f"file is outside the cc0, fullframe and josh sets: {relative}")
        files.append((relative, path))
    files.sort(key=lambda item: item[0])
    return files


def write_tar(corpus: Path, files: Iterable[tuple[str, Path]], out: Path | None) -> tuple[int, str]:
    destination = out.open("wb") if out is not None else None
    writer = DigestWriter(destination)
    try:
        with tarfile.open(fileobj=writer, mode="w|", format=tarfile.USTAR_FORMAT) as archive:
            for relative, path in files:
                info = tarfile.TarInfo(relative)
                info.size = path.stat().st_size
                info.mode = 0o644
                info.mtime = 0
                info.uid = 0
                info.gid = 0
                info.uname = ""
                info.gname = ""
                with path.open("rb") as source:
                    archive.addfile(info, source)
    finally:
        if destination is not None:
            destination.close()
    return writer.size, writer.hexdigest()


def build_manifest(corpus: Path) -> dict[str, object]:
    files = corpus_files(corpus)
    entries: list[dict[str, object]] = []
    for relative, path in files:
        set_name = relative.split("/", 1)[0]
        provenance = SETS[set_name]
        entries.append(
            {
                "path": relative,
                "set": set_name,
                "bytes": path.stat().st_size,
                "sha256": sha256_file(path),
                "licence": provenance["licence"],
                "source": provenance["source"],
                "source_url": provenance["source_url"],
            }
        )
    asset_bytes, asset_sha256 = write_tar(corpus, files, None)
    return {
        "corpus_tag": CORPUS_TAG,
        "asset_name": ASSET_NAME,
        "asset_bytes": asset_bytes,
        "asset_sha256": asset_sha256,
        "created": CREATED,
        "file_count": len(entries),
        "files": entries,
    }


def manifest_text(manifest: dict[str, object]) -> str:
    return json.dumps(manifest, indent=2, ensure_ascii=False) + "\n"


def command_manifest(args: argparse.Namespace) -> int:
    manifest = build_manifest(args.corpus.resolve())
    text = manifest_text(manifest)
    if args.write:
        DEFAULT_MANIFEST.parent.mkdir(parents=True, exist_ok=True)
        DEFAULT_MANIFEST.write_text(text, encoding="utf-8")
        print(f"wrote {DEFAULT_MANIFEST}")
    else:
        sys.stdout.write(text)
    return 0


def command_pack(args: argparse.Namespace) -> int:
    corpus = args.corpus.resolve()
    files = corpus_files(corpus)
    output = args.out.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    asset_bytes, asset_sha256 = write_tar(corpus, files, output)
    print(f"packed {output} bytes={asset_bytes} sha256={asset_sha256}")
    return 0


def command_verify(args: argparse.Namespace) -> int:
    corpus = args.corpus.resolve()
    manifest_path = args.manifest.resolve()
    if not corpus.is_dir():
        print(f"missing corpus directory: {corpus}")
        return 1
    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        print(f"cannot read manifest {manifest_path}: {error}")
        return 1

    problems = 0
    for entry in manifest.get("files", []):
        relative = entry["path"]
        candidate = corpus / Path(relative)
        try:
            candidate.resolve().relative_to(corpus)
        except ValueError:
            print(f"unsafe manifest path: {relative}")
            problems += 1
            continue
        if not candidate.is_file():
            print(f"missing file: {relative}")
            problems += 1
            continue
        actual_bytes = candidate.stat().st_size
        if actual_bytes != entry["bytes"]:
            print(f"wrong size: {relative}: expected {entry['bytes']}, got {actual_bytes}")
            problems += 1
        actual_sha256 = sha256_file(candidate)
        if actual_sha256 != entry["sha256"]:
            print(
                f"wrong digest: {relative}: expected {entry['sha256']}, "
                f"got {actual_sha256}"
            )
            problems += 1
    if problems:
        return 1
    print(f"verified {manifest.get('file_count', 0)} files with {manifest_path}")
    return 0


def parser() -> argparse.ArgumentParser:
    result = argparse.ArgumentParser(description=__doc__)
    commands = result.add_subparsers(dest="command", required=True)

    manifest = commands.add_parser("manifest", help="compute the corpus manifest")
    manifest.add_argument("--corpus", required=True, type=Path)
    manifest.add_argument("--write", action="store_true")
    manifest.set_defaults(function=command_manifest)

    pack = commands.add_parser("pack", help="build the deterministic corpus tar")
    pack.add_argument("--corpus", required=True, type=Path)
    pack.add_argument("--out", required=True, type=Path)
    pack.set_defaults(function=command_pack)

    verify = commands.add_parser("verify", help="verify a restored corpus")
    verify.add_argument("--corpus", required=True, type=Path)
    verify.add_argument("--manifest", required=True, type=Path)
    verify.set_defaults(function=command_verify)
    return result


def main() -> int:
    args = parser().parse_args()
    try:
        return args.function(args)
    except (OSError, ValueError, tarfile.TarError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
