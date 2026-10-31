# Hosted RAW corpus baseline: the four RAW rows and the inventory row run green on all three hosted OSes at e74d721

Date: 2026-10-31. Brief: the conductor's corpus-record dispatch of 2026-10-31.
Documentation only. No code, workflow, manifest or script was changed; the only file written is this report.
Every number below has its re-derivation command beside it. Long hex ids appear as short ids only; derive the
long id with `git rev-parse <short>`. No digest is quoted here: `ci/raw-corpus/manifest.json` owns them.

## 1. The corpus and its home

- **Size and sets:** 654 MB, sampled 2026-10-31. Re-derive: `du -sh /Users/josh/Fotella-Corpus/raw`. Two sets,
  `cc0/` and `josh/`. Re-derive: `ls /Users/josh/Fotella-Corpus/raw`.
- **File count:** 18 files, each with a per-file digest in the manifest. Re-derive:
  `python3 -c "import json;print(len(json.load(open('ci/raw-corpus/manifest.json'))['files']))"`.
- **Release:** tag `raw-corpus-2026-10-31`, one asset `fotella-raw-corpus-2026-10-31.tar`, 685,486,080 bytes.
  Re-derive: `gh release view raw-corpus-2026-10-31 --json tagName,url,assets`. GitHub's own asset `digest`
  field matches the manifest's `asset_sha256`; compare the two outputs.
- **The three repository files:**
  - `ci/raw-corpus/manifest.json`, the committed manifest.
  - `ci/raw-corpus/PROVENANCE.md`, its provenance note.
  - `scripts/raw-corpus.py`, the verifier, with `manifest`, `pack` and `verify` subcommands.
- **Tag target:** the tag resolves to the commit that carries the manifest, `b7f67fe`. Re-derive:
  `git ls-remote --tags origin`.

## 2. The three commits

Re-derive each long id with `git rev-parse <short>`.

| Short id | Carries |
|---|---|
| `b7f67fe` | the manifest, the provenance note and the verifier |
| `353cd3c` | the `raw-corpus` job |
| `e74d721` | the row guards and the inventory-row test target |

## 3. The deliverable run

Run `41243991412`, event `push`, head `e74d721`, conclusion `success`, six jobs and all six `success`: the three
`build and tests` jobs (macOS, Windows, Linux) and the three `RAW corpus` jobs. Re-derive:
`gh run view 41243991412 --json conclusion,headSha,jobs`.

The head equals the local and remote main tip: `git rev-parse HEAD` and `git ls-remote origin refs/heads/main`
both gave `e74d721` before this note was committed.

## 4. What each platform ran

From the job logs: `gh run view 41243991412 --job <id> --log | grep "test result:"`, with job ids from the run
view above. Every row printed `test result: ok. 1 passed; 0 failed; 0 ignored` on every platform. The four RAW
rows report `17 filtered out` and the inventory row `47 filtered out`, so the row itself ran; the filter did not
select nothing.

| Row | macOS | Linux | Windows | Filtered out |
|---|---|---|---|---|
| DNG edit, restart, reopen | 17.75s | 39.98s | 97.57s | 17 |
| RAF edit, restart, reopen | 62.19s | 137.09s | 188.41s | 17 |
| DNG preview-to-export | 36.96s | 65.00s | 90.13s | 17 |
| RAF preview-to-export | 97.33s | 192.73s | 260.16s | 17 |
| Corpus family inventory | 0.00s | 0.00s | 0.00s | 47 |

## 5. The restore path as observed on the runners

- The asset is fetched with `gh release download "$RAW_TAG" --repo joshuadsutcliff/Fotella --pattern "$RAW_ASSET"`
  under `GH_TOKEN`.
- The archive digest is checked against the manifest inside the step, then the tar is extracted.
- `scripts/raw-corpus.py verify --corpus raw-corpus --manifest "$RAW_MANIFEST"` then prints its line, for
  example on Linux `verified 18 files with .../ci/raw-corpus/manifest.json`.
- The interpreter probe selected Python 3.15.1 on macOS, 3.14.4 on Linux and 3.12.10 on Windows. Re-derive:
  `gh run view 41243991412 --job <id> --log | grep "^.*Python 3\."`.
- No cache is used for the corpus. The release asset is the home, and a provider cache would hide a deleted
  asset, per the settled ruling.

## 6. The defect found and fixed before that run

Run `41243229637` at `353cd3c` is also green, all six jobs `success`. Re-derive:
`gh run view 41243229637 --json conclusion,headSha,jobs`. But its inventory-row step ran **zero** tests and
exited 0: its log shows `running 0 tests` and `test result: ok. 0 passed; ... 0 filtered out` on macOS, Linux
and Windows. Re-derive: `gh run view 41243229637 --job <id> --log | grep "running 0 tests"`.

The cause: the row is not in the library target. `crates/fotella-app/src/lib.rs:14-28` declares the app modules
(`edits`, `raw`, `sidecar`, `thumbs`) under `#[cfg(not(any(test, doctest)))]`, and libtest test names carry the
module path, so `--exact` with a bare function name matches nothing.

`e74d721` points the step at `--bin fotella` with the full name
`raw::tests::corpus_raw_families_map_to_the_isolated_worker`, and every one of the five row steps now fails with
`::error::` unless its own log shows `test result: ok. 1 passed`.

Stated plainly: a green run had tested nothing. The guards are what make a filter that matches nothing fail the
job, so a green RAW corpus job now means the row ran and passed.

## 7. The default suite

The `build-and-test` job is unchanged and green in the same run, with no corpus environment variable set. The
conductor's local run with `FOTELLA_RAW_CORPUS` unset summed 725 passed, 0 failed and 9 ignored across 80 test
binaries, on a tree that also carried another lane's uncommitted work. That figure is the conductor's, not
re-derived here. The hosted three-OS jobs are the authoritative figure for the committed tree.

## 8. Open follow-ups (recorded, not fixed)

- **Tar extraction filter:** the Windows runner's Python 3.12.10 prints a `DeprecationWarning` that Python 3.14
  will change the default tar extraction filter (`<stdin>:23`). The step needs an explicit filter argument before
  the runner images move. Re-derive: `gh run view 41243991412 --job <windows RAW corpus id> --log | grep DeprecationWarning`.
- **Doubled runs on release:** every push and the release tag each spawn a run, so a tag created by
  `gh release create` triggers a second `push` run at the same head, as run `41243217949` did (head `b7f67fe`).
  Re-derive: `gh run view 41243217949 --json event,headSha,conclusion`.
- **Windows VM:** the four RAW rows still do not run on the Windows VM `sigmagamehostvm`, which has no corpus.

## 9. Verification pairing

- **Authored by Codex:** the manifest, provenance note, verifier and the `raw-corpus` job.
- **Written by Claude:** the publish, the defect fix and this record.
- **Verified by the conductor:** the release digest, the manifest against an independent digest pass over the
  corpus, the four rows against an extracted copy of the published archive, and the run's job conclusions from
  the GitHub API. I did not repeat those checks; I re-read the run, release, tag and logs with the commands
  above.

[claude-code 2026-10-31]
