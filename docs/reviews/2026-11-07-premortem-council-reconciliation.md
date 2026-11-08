# Fotella pre-mortem, council reconciliation

Date 2026-11-07. Audited head `08b7d96`. Reconciles three independent seat notes:

- `docs/reviews/2026-11-07-premortem-fable.md` (Claude seat, frontier advisor)
- `docs/reviews/2026-11-07-premortem-astra.md` (not written; see the seat note below)
- `docs/reviews/2026-11-07-premortem-argon.md` (Argon seat, agy)
- `docs/reviews/2026-11-07-premortem-kiro.md` (Kiro seat, on `gpt-5.6-sol`)

**The Codex seat did not run.** Astra was dispatched and died on an exhausted Codex allowance, so it produced nothing, and its configured subagent model name was rejected outright. Kiro took the third seat at Josh's direction, on Kiro's top GPT tier rather than its default. So this is three independent passes, but not the exact three seats the council normally convenes, and the Codex seat has not been heard.

## 1. The verification result, and a correction I owe

One measurement was taken and shared by all three seats, so their numbers are comparable rather than three separate builds. `scripts/build-app.sh` then `cargo test --workspace --no-fail-fast`, then the same with `-- --ignored`.

- `BUILD_EXIT=0`. The application builds.
- `WORKSPACE_TEST_EXIT=0`. **The default workspace suite is green at this head.**
- `IGNORED_TEST_EXIT=101`. The explicit ignored run fails.
- Summed over every `test result:` line in that log: `passed=1840 failed=40 ignored=47`.
- `#[test]` declarations: `declarations=1800`, from `rg -c '#\[test\]|#\[tokio::test\]' crates --glob '*.rs'`.

Split by pass, as the Fable seat did: the default pass is 1833 passed and 0 failed with 47 ignored; the ignored pass is 7 passed and 40 failed.

**My first run of the ignored set was under-provisioned and 39 of its 40 failures were my setup, not the code.** The tests refuse to pass by skipping. They need environment variables that I did not set:

- `FOTELLA_RAW_CORPUS`, 35 or 36 failures depending on how they are counted. The corpus exists at `/Users/josh/Fotella-Corpus/raw`.
- `FOTELLA_RAW_FULLFRAME`, one failure. **No full-frame CR3 sample directory exists anywhere under `/Users/josh/Fotella-Corpus`**, so this test cannot pass on this machine at all and its evidence is missing rather than broken.
- `FOTELLA_ORACLE_PYTHON`, two failures.
- `FOTELLA_CUPS_QUEUE`, one failure.

A corrected run with the corpus, the oracle tool and the CUPS queue provisioned is recorded at `/Users/josh/.hermes/cache/scratch/fotella-1p0/premortem/verify-ignored-provisioned.log`. It does not set `FOTELLA_RAW_FULLFRAME`, because the samples do not exist.

**It still fails, and the reason is the finding.** `IGNORED_PROVISIONED_EXIT=101`, `passed=15 failed=32 ignored=0`. Provisioning moved eight tests from failed to passed, being the two PDF oracle tests, the live CUPS submission, and five others. The remaining 32 split cleanly:

- **31 fail because a named corpus file is absent.** The tests name their own fixture and the path: `Canon EOS 90D: corpus file /Users/josh/Fotella-Corpus/raw/cc0/canon-eos-90d-4650.cr3 is missing` (`crates/fotella-image/tests/raw_corpus_rows.rs:31`), `sony: /Users/josh/Fotella-Corpus/raw/cc0/sony-ilce-7m3-2415.arw is missing` (`crates/fotella-app/src/raw.rs:440`), `missing corpus sample: /Users/josh/Fotella-Corpus/raw/cc0/om-system-om-1-5283.orf` (`crates/fotella-image/tests/raw_worker.rs:298`), and one at `raw_worker.rs:318` for the full-frame samples.
- **1 cannot pass on any machine as the code stands**: `unported_v2_op_returns_not_in_render_version`.

**So the corpus that exists on this machine is not the corpus these tests require.** Nineteen files sit under `/Users/josh/Fotella-Corpus/raw`, and they are not the per-body and per-vendor samples the tests name. The consequence is the part that matters: **the per-body Canon coverage, the per-vendor mapping rows and the measured-reservation rows have no runnable fixture on this machine, so their evidence is absent rather than stale.** A green reading of those rows cannot be produced here by setting an environment variable. Someone has to put the samples in place, or retire those rows with the reason recorded.

**The one failure that is not an environment artefact.** `unported_v2_op_returns_not_in_render_version` in `crates/fotella-edit/tests/increment6_float_reference.rs` falls over when forced, and its own ignore annotation says why: the refusal it tests cannot be induced through the public API, and the only check of that branch is a `#[cfg(test)]` unit test in the same file. So the all-ignored command cannot go green without changing that test's contract, on any machine, provisioned or not.

## 2. The verdict is unanimous

**Fable: not ready. Argon: not ready. Kiro: not ready.**

Three seats, three methods, one answer. No seat found grounds for claiming 1.0, and none found the other two's concerns to be unfounded.

## 3. Where the seats converge, which is the weight of the finding

These were reached independently by more than one seat. A finding that two seats found from different directions is the closest thing this process gives to corroboration.

| Finding | Who | Decisive citation |
|---|---|---|
| **The filesystem watcher is built and tested but never started by the desktop app.** Names its own consequence: a scan-always folder is not actually watched. | all three | `crates/fotella-app/src/library.rs:245`, `library.rs:7-8` |
| **Erase-from-card removes the source without re-checking the destination copy.** The one path in the product that deletes a user's only copy trusts an import it never looks at again. | Fable, Kiro | `crates/fotella-app/src/import.rs:1517-1602`, `:1533`, `:1575` |
| **Large parts of the workspace are unreachable from the binary.** Argon: six crates are four-line stubs and four more tested crates have no caller. Kiro reaches the same by the wiring route. | Argon, Kiro, Fable | `crates/fotella-legacy/src/lib.rs:697`, `crates/fotella-video`, `crates/fotella-agent` |
| **The CPU or GPU setting is a selector with one real option.** Every render passes an error for the GPU backend, so the five kernels are reachable only from tests. | Fable, Argon | `crates/fotella-ui/src/gallery.rs:6809`, `crates/fotella-app/src/edits.rs:307` |
| **Wide-gamut display colour management cannot arm.** An empty observation constant forces every platform to the sRGB fallback and the menu item is drawn disabled. | Fable, Argon | `crates/fotella-image/src/display.rs:351` |
| **RAW is a functional hole, not just a coverage gap.** RAW photos cannot be printed or used in collages at all, and RAW and V3 records disable about twelve editing tools and fail default export. | Argon, Kiro | `probe_source_file`, `crates/fotella-print/src/compose.rs:1069`, `crates/fotella-ui/src/gallery.rs:2581` |
| **Platform behaviour is incomplete and inconsistent.** Trash delete is macOS only, undoing it is in-memory and does not survive a restart, and desktop actions on Windows call a Linux opener. | Fable, Kiro, Argon | `crates/fotella-ui/src/gallery/desk.rs:88-102`, `crates/fotella-ui/src/gallery/commands.rs:176,183,219` |
| **User-visible copy and controls contradict the code.** Unbound `Cmd+O`, `Cmd+M` and `Cmd+P`, disabled toolbar buttons with stale reasons, and a README sentence asserting the 1.0 scope is met. | Fable, Argon, Kiro | `crates/fotella-ui/src/gallery/commands.rs:176,183,219`, `README.md:32` |
| **CI is manual only**, so no push is verified on three platforms. | Fable, Argon | `.github/workflows/ci.yml:14-15` |

## 4. Single-seat findings worth keeping on the list

Each is one seat's, unconfirmed by another, and each is specific enough to check.

- **A corrupt or newer index stops the app before a window opens**, with no quarantine and rebuild path, so the user's recourse is to delete `library.sqlite` by hand. (`crates/fotella-app/src/main.rs:322-323`, `crates/fotella-catalog/src/index.rs:1147-1180`.) Fable.
- **Two sidecar writers share no lock**, so a star or caption write overlapping an edit save can silently drop the other's change. Both writes are atomic individually, which is why the file is never torn and the loss is quiet. (`crates/fotella-app/src/metadata.rs:270-280`, `crates/fotella-app/src/edits.rs:83`.) Fable.
- **V1 export and print need 68 to 80 bytes per pixel in one contiguous lease** without evicting cached thumbnails, which refuses ordinary 12 to 48 megapixel photos on an 8 or 16 GB machine. (`crates/fotella-edit/src/render.rs:212-238`, `crates/fotella-print/src/compose.rs:527-535`.) Argon. This is the finding I would check first, because it would fail on the machines the product is aimed at.
- **A completed output-journal record with a bad checksum is treated as a torn append.** Kiro.
- **CUPS deadlines do not stop the worker or its child process.** Kiro.
- **Sidecar reads have no size bound.** Kiro.
- **Straighten runs after crop**, so a crop cannot trim straighten's transparent corners. Already an open `[1.0]` item. Fable.
- **Guided import lacks duplicate detection, per-photo selection, a destination choice and a Cancel button**, and direct camera connection returns unsupported. Argon.
- **`.picasa.ini` courtesy metadata seeding is passed `None` in production**, so it is compiled-in but off. Argon.

## 5. One method difference the council should settle

The two parity matrices do not share a denominator. Kiro groups capabilities into **39** and finds **14 present and wired**. Argon lists **42** desktop capabilities and finds **12 present and wired**, 3 present and unwired, 17 partial, 10 absent. Both built their lists from the legacy layout spec, the project's own documents, and marked general Picasa knowledge.

They agree on the shape and disagree on the count, which means the count is a property of the list rather than of the product. **The council should settle one list before any work is scheduled off it**, and until then the honest statement is "roughly a third of Picasa's desktop capability surface is present and reachable", with the per-row detail in the two notes.

Argon's absent list is the most concrete single artifact from the pass: tree and flat folder toggle, inline file rename, toolbar date filter, toolbar colour filter, People and faces, Places and geotagging, Effects Round 2, batch edit and rename, HEIC, AVIF and JXL decode, and poster, pile and multi-exposure modes.

## 6. What this means for the 1.0 claim

The claim the council was asked to test is 1:1 Picasa 3.9 parity. **Nobody should make it.** Every seat refused it, and the gap is structural rather than a matter of finish: whole capability families are absent, and the pieces that exist are partly unreachable.

**The narrower claim Fable offers, which I would take to Josh as the only defensible one, is "1.0 of the ratified macOS scope, with named gaps".** That is a different product promise, and it still needs, at minimum:

1. The erase path re-checked before it unlinks, since it is the one path that destroys a user's only copy.
2. The RAW corpus pass run green with the corpus provisioned, and the full-frame samples either obtained or the test retired with the reason recorded.
3. The release artifact passing its own smoke checks, which today fails by its own report.
4. The README sentence corrected, so the front page stops asserting a scope the code does not meet.
5. Every open `[1.0]` item in `docs/TODO.md` either landed or moved to `[1.x]` by Josh's word.

## 7. What is still unverified, and should not be read as clean

- **No leg of the GUI was exercised by any seat.** All three worked from source. Nothing here proves a window renders, that the print dialog opens, or that a click reaches any of the code cited.
- **Windows and Linux runtime paths were inspected statically** and through cross-platform unit tests. No seat ran the binary on either.
- **Three of twenty crates were never probed** for reachability by any seat's inventory.
- **The `unsafe` blocks were not reviewed.** Fable counts about forty across the UI and image crates, all FFI with SAFETY comments.
- **The Codex seat has not been heard**, and it is the seat most likely to disagree with a conclusion reached by reading alone.

[hermes 2026-11-07]
