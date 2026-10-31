# RAW corpus provenance

Fotella's hosted RAW corpus is published under release tag `raw-corpus-2026-10-31` as
`fotella-raw-corpus-2026-10-31.tar`.

The `cc0/` set contains public-domain camera samples from [raw.pixls.us](https://raw.pixls.us/)
under CC0 1.0 Universal. The `josh/` set contains Josh Sutcliff's own camera files. He retains all
rights and licenses them to this repository for test use.

`manifest.json` is the authority for the archived file list, byte counts, SHA-256 digests, and
provenance. Each set's `SHA256SUMS.txt` is archived as data. The `cc0/SHA256SUMS.txt` file lists
itself with the digest of an empty file because it was written while its list was generated. The
corpus remains unchanged, and consumers use the committed manifest for verification.

From the repository root, verify a restored corpus with:

```sh
python3 scripts/raw-corpus.py verify --corpus /path/to/restored/root --manifest ci/raw-corpus/manifest.json
```

[codex 2026-10-31]
