# fotella round 3 council ballot

Cast 2026-10-16 by the deep-reasoning tier, per the standing rule that votes come from the frontier models
and not from the worker models that did the building. Three voters, one item list, one ballot.

Coordinator's own verification of the round, given to every voter: workspace builds clean, `cargo test
--workspace` reports 96 passed and 0 failed, strict linting clean on all five touched crates, each named
API confirmed present in the source, round committed as `86899b7`.

## Tally

| Voter | Tier and how reached | Item A: accept round 3 | Item B: round 4 = step 3, editing and export |
|---|---|---|---|
| Fable | Anthropic frontier, `/advisor-proxy` | DISAGREE, narrowly | DISAGREE as scoped, gate it |
| Sol | `gpt-5.6-sol`, reasoning effort high | AGREE | DISAGREE |
| Argon | Google frontier, Gemini web chat | DISAGREE | DISAGREE |

**Item A: 1 agree, 2 disagree.** Sol accepts the artifacts as scoped and disclosed; Fable and Argon accept
the commit but not the description attached to it.

**Item B: unanimous DISAGREE.** All three voters independently refused to send round 4 straight into pixel
maths, export and print. They agree the sequencing is right and want it gated, not reordered. Round 4 opens
with the trust checks below, then one editing-to-export vertical slice rather than all four features at once.

## What the ballot found that the build round did not

Two independent voters, Fable and Sol, raised the same defect without conferring: `prune_missing` can
destroy a catalog when storage is unavailable.

Verified against the source at `86899b7`:

```rust
pub fn prune_missing(&mut self) -> Result<Vec<String>> {
    let existing = self.all_paths()?;
    let gone: Vec<String> = existing
        .into_iter()
        .filter(|p| !Path::new(p).exists())
        .collect();
    self.delete_paths(&gone)?;
    Ok(gone)
}
```

There is no root-availability guard anywhere in `index.rs`, and this is the only existence check in the
file. A photo root on an external volume that is unmounted reads as absent, so every row under it is
deleted from the index. `prune_to_paths` is better since it takes an authoritative scanned set, but it
prunes whatever the caller omits, so an empty set wipes the index. The index is rebuildable and no photo is
ever touched, so the damage is recoverable, which is why it is a hazard rather than data loss. It is still
a defect the worker round shipped and its own tests passed.

## Ranked trust checks, merged

Ranked by how many voters put each first, then by how much is built on top of it.

1. **A real legacy-app-written legacy sidecar fixture.** All three voters rank this first. The lossless writer
   has never been tested against a sidecar the legacy photo manager itself wrote, and round 3 widened it with a new section.
   Obtain one from a real the legacy photo manager install, byte-compare a read-and-write no-op, then let the legacy photo manager touch a file
   carrying `[fotella.edit:<file>]` and confirm it survives. Nothing in the repo can settle this.
2. **EXIF orientation in the library layer.** Raised by all three. `fotella-image` and `fotella-thumb`
   contain no orientation handling, confirmed by grep, so every caller other than the app helper renders
   rotated thumbnails. Proposed test: eight asymmetric fixtures tagged orientation 1 through 8, asserted on
   output pixels. All eight fail today, and the failing test is the spec.
3. **Reproduce the performance numbers on the host.** All three. Cold and warm, fixed corpus, release
   build, median and spread over ten or more iterations, plus a staleness probe that touches a source mtime
   and confirms regeneration.
4. **Settle the undo contract.** All three. The `Applied` record is in-memory only. Decide whether
   "lossless undo" includes an application restart, then encode the ruling as a test. If it does, the
   shipped implementation fails that gate until a journal exists.
5. **Toolchain floor.** All three. `fotella-agent` requires Rust 1.88 via its pinned MCP library while the
   workspace declares 1.80. Decide: unified 1.88, per-crate floors, or pin an older MCP version.
6. **Prune safety on unavailable roots.** Fable and Sol, independently. Add the guard and a test that an
   unmounted or unreadable root preserves records.
7. **Proposal queue durability and MCP boundary.** Fable and Sol. Read the write path against
   temp-write, sync, rename, parent-sync, then kill writers at each boundary and assert the file always
   parses as valid versioned JSON. Confirm no confirm or apply tool is exposed.
8. **Cleanup pass on the reports themselves.** Fable: relabel "lossless undo" as session-scoped, and
   record the toolchain-floor move as a council decision rather than a worker's report. Argon: treat the
   face-name migration as a planning question rather than listing it as a round 3 defect.

## Raw ballots

### Fable, Anthropic frontier, reached through `/advisor-proxy`

ROUND 3 COUNCIL BALLOT RESPONSE

**ITEM A: DISAGREE, narrowly.** Accept the commit, but do not accept "the outcome as delivered". Two self-reports do not match the artifact, and one decision was made without ratification.

1. "Lossless undo" is not what shipped. The Applied record with previous values is in-memory only. The sidecar persists the current stack, not the prior values. After a process exit the undo information is gone. The feature is a lossless edit stack with session-only undo. Relabel it or add a journal. Accepting the round as described ratifies a claim the code does not back.
2. Item 3 fixed orientation in the wrong layer. Claude bypassed fotella-thumb because the library generator drops EXIF orientation. The coordinator confirmed by grep that fotella-image and fotella-thumb contain no orientation handling at all. The app is right and the library is wrong. Every other present or future caller of the crate generator (export, print, any CLI) produces rotated thumbnails. The deviation was correct as a stopgap. Leaving the library defective is a known unfixed bug delivered inside a "done" round.
3. Codex's toolchain floor move from 1.80 to 1.88 is a workspace-wide constraint introduced by a dependency pin, not by a council decision. It belongs in the ballot, not in a worker's report.

The coordinator's build, test, lint and API-presence verification is good, and I weigh it. It establishes that the code compiles and that the tests that exist pass. It does not establish that the tests check the properties the reports claim.

**ITEM B: DISAGREE as scoped.** Step 3 is the right next step of the ratified plan, and I do not propose reordering the plan. I propose gating it. Editing and export sit directly on top of two unproven surfaces:
- The lossless legacy sidecar writer. Round 3 widened it with a new section, and no real the legacy photo manager sidecar has ever been tested. Two agents have flagged this, one of them twice.
- The orientation pipeline. Export must write correctly oriented pixels or tags, and the library layer cannot do that today.

Building tuning maths and print on those is building on sand. Round 4 scope: trust checks 1 through 3 below are entry criteria, then step 3. If the real sidecar check cannot be run because no legacy-app-written file can be obtained, that is a project-level blocker. It should be surfaced to Josh as such, not absorbed.

**RANKED TRUST CHECKS**

1. **Real the legacy photo manager sidecar round-trip.**
   - This cannot be settled without a legacy sidecar that the legacy photo manager itself wrote. Obtain one (an old Windows machine or VM running the legacy photo manager 3.9, or an archived photo folder) and drop it in as a fixture.
   - Read it, write it unchanged, and byte-compare (cmp or sha256sum before and after).
   - Then write a [fotella.edit:<file>] section, open the folder in real the legacy photo manager, let the legacy photo manager touch the file, and confirm the fotella section survives.
   - Inference: most INI readers tolerate unknown sections, but a writer that regenerates the whole file would drop it. That is silent data loss for fotella.
   - This needs the legacy photo manager running. Nothing in the repo can prove it.

2. **Orientation in the library layer.**
   - Generate eight asymmetric test JPEGs tagged EXIF orientation 1 through 8 (exiftool -Orientation=N). Run the fotella-thumb generator on each and assert the expected corner pixel.
   - All eight will fail today, and that failing test is the spec.
   - Until it passes, treat every thumbnail and every export path that does not route through the app helper as wrong.

3. **Performance numbers.**
   - These are not settleable from the brief. On the host: clear the cache directory, then run the all-thumbnails path under hyperfine or a criterion bench with 10 or more iterations, cold then warm. Record median and spread.
   - Add a correctness probe on the cache: touch a source file's mtime and confirm the thumb regenerates rather than serving stale bytes. A fast cache that never invalidates would produce exactly the reported numbers.

4. **Proposal queue durability.**
   - Read the write path and confirm the sequence is temp write, sync_all, rename, open parent, sync_all.
   - Then run a kill test: write proposals in a loop while sending SIGKILL at random intervals. Parse the file after each kill and assert it is always valid versioned JSON.
   - Inference: on Darwin, std's File::sync_all is intended to issue F_FULLFSYNC. Confirm against the std docs for the pinned toolchain rather than trusting my recall.

5. **Undo persistence, to force honest labeling.**
   - Apply an op, drop all in-memory state, reload from the sidecar, and attempt undo. It will fail.
   - Either the test documents the limitation and the report wording changes, or a journal gets added.
   - Grep for previous or prev in fotella-edit and confirm no disk write of those values.

6. **Prune safety on absent roots.**
   - Run prune_missing against a catalog whose root directory is unmounted or renamed.
   - Inference: a naive exists() check deletes the whole catalog when an external drive is unplugged.
   - The test should assert that prune refuses or skips when the root itself is missing.

7. **Toolchain floor claim.**
   - Run cargo metadata, locate the MCP dependency, and read its rust-version. Then run cargo +1.80 check and cargo +1.88 check.
   - Grep rust-version in every Cargo.toml to see what is actually declared now.
   - If 1.80 fails only because of that dependency, the council decides whether to accept 1.88 or pin an older MCP version.

8. **MCP surface has no confirm or apply.**
   - Launch the server over stdio, send a tools/list request, and read the returned tool names.
   - Grep confirm and apply in fotella-agent/src to confirm nothing is exported.
   - The claim is probably true. The check is cheap, and it is the security boundary.

9. **Lossless writer preserves the legacy photo manager key grammar with the new section present.**
   - Use a fixture with the legacy photo manager's own keys plus a fotella.edit section. Round-trip it and byte-compare.
   - This is the in-repo half of check 1 and should pass today. If it does not, nothing else in fotella-edit is trustworthy.

Item (f), face-name migration, is a round 4 planning question, not a round 3 trust check. It is unproven because it is unbuilt. The ballot should say that rather than list it as a defect.

### Sol, `gpt-5.6-sol` at high reasoning effort

## Ballot

### Item A: AGREE

I read “as delivered” as acceptance of the scoped implementation and its disclosed limitations. The coordinator independently established compilation, 96 passing tests, strict lint cleanliness, and API presence. That is enough to accept the round’s artifacts.

This vote does not validate:

- The thumbnail timings.
- Compatibility with genuine the legacy photo manager sidecars.
- Restart-persistent undo.
- Power-loss durability of the proposal queue.
- The face migration design.

The thumbnail deviations are technically defensible. Priority and cancellation matter for a scrolling grid, and retaining orientation handling avoids a known rendering defect. Their rationales still need behavioral tests. An explanation alone does not establish that the existing pool was unusable.

The MCP boundary is well chosen. Keeping confirmation and apply outside the exposed protocol materially limits an untrusted agent. Its security claim depends on proving that every exposed tool leaves the catalog unchanged.

The local manifests confirm the MSRV inconsistency: the [workspace manifest](/Users/josh/Github/fotella/Cargo.toml:28) declares 1.80 while [fotella-agent](/Users/josh/Github/fotella/crates/fotella-agent/Cargo.toml:6) declares 1.88.

### Item B: DISAGREE

Round 4 should begin with a trust-closure gate, followed by one editing-to-export vertical slice.

Sidecar compatibility and undo semantics directly underpin editing. EXIF orientation currently lives at the app layer. Inference: a future export path using `fotella-image` could produce incorrectly oriented output. Adding tuning maths, modern filters, export, and print at once would spread those unresolved contracts across more code.

After the gates below pass, I would implement one representative edit through preview, persistence, undo, and export. Exposure or crop would make a useful first slice. Modern filters and print can follow once that path is proven.

## Ranked trust checks

1. **Genuine the legacy photo manager sidecar interoperability**

   Obtain a sidecar written by the legacy photo manager. Add `legacy_real_sidecar_roundtrip` to the existing catalog integration tests, then run:

   ```sh
   cargo test --locked -p fotella-catalog --test catalog legacy_real_sidecar_roundtrip -- --exact --nocapture
   ```

   Require byte-identical no-op output, preservation of unknown keys and formatting, and a surgical removal that changes only the intended material.

   Code tests cannot fully settle interoperability. Original the legacy photo manager must write the fixture and reopen the Fotella-modified sidecar on a machine capable of running the legacy photo manager.

2. **Prune safety when storage is unavailable**

   Inference: a missing path could represent an offline volume rather than a deleted photo. The brief does not establish a root-availability guard.

   Add tests covering deleted files, unavailable roots, permission failures, symlinks, and transactional rollback:

   ```sh
   cargo test --locked -p fotella-catalog --test catalog prune_ -- --nocapture
   ```

   An unavailable or unreadable root must preserve catalog records. Only confirmed absences inside an available, explicitly scoped root should be pruned.

3. **Undo contract across restart**

   Decide whether “lossless undo” includes application restart. Then encode the ruling:

   ```sh
   cargo test --locked -p fotella-edit --test edit restart_undo_contract -- --exact --nocapture
   ```

   If restart undo is required, the disclosed implementation fails this gate until it has a durable journal. If undo is session-scoped, the test and UI contract must state that behavior explicitly.

4. **EXIF orientation through every image path**

   Use asymmetric fixtures for EXIF orientations 1 through 8 and compare exact output pixels:

   ```sh
   cargo test --locked -p fotella-image exif_orientation_matrix -- --nocapture
   cargo test --locked -p fotella-thumb --test pipeline exif_orientation_matrix -- --nocapture
   cargo test --locked -p fotella-app exif_orientation_matrix -- --nocapture
   ```

   The same canonical decode behavior should feed thumbnails, previews, and future exports. A native-app run displaying all eight fixtures is still needed to confirm rendering integration on the target host.

5. **MCP trust boundary and queue crash behavior**

   First exercise the real child process and current surface:

   ```sh
   cargo test --locked -p fotella-agent --test agent_surface -- --nocapture
   cargo test --locked -p fotella-agent --test stdio_transport -- --nocapture
   ```

   Require an exact tool list, rejection of confirmation and apply calls, malformed-message handling, clean EOF behavior, and an unchanged catalog after every exposed call.

   Add a process-level crash and concurrency target:

   ```sh
   cargo test --locked -p fotella-agent --test proposal_queue_crash -- --nocapture
   ```

   Kill writers at each persistence boundary and invoke two writers concurrently. Recovery must yield either the complete old queue or complete new queue, never truncated JSON or silently lost accepted proposals. Actual sudden-power-loss durability requires running the harness against the target filesystem, ideally with a VM or controlled power-failure setup.

6. **Thumbnail scheduling and cache recovery**

   Use a blocking fake decoder so ordering is deterministic:

   ```sh
   cargo test --locked -p fotella-app thumb_loader_ -- --nocapture
   cargo test --locked -p fotella-thumb --test pipeline cache_ -- --nocapture
   ```

   Prove newest-visible-first scheduling, skipping of scrolled-past work, bounded concurrency, corrupt-index recovery, corrupt-blob recovery, and correct index state around inserts 255 through 257.

7. **Thumbnail performance claim**

   Add a reproducible benchmark target, then run:

   ```sh
   cargo bench --locked -p fotella-app --bench thumb_loader
   ```

   Use a fixed representative corpus, a release build, at least 30 warm runs, and report median plus p95. Validate the uncached case separately by clearing Fotella’s cache between samples.

   The reported 83 to 100 ms figure cannot be settled from this brief. Confirming that exact figure requires the same host, corpus, build, and filesystem conditions used for the original measurement.

8. **Rust support floor**

   On CI images containing the named toolchains and Clippy component, run:

   ```sh
   rustup run 1.80.0 cargo check --locked --workspace --exclude fotella-agent --all-targets
   rustup run 1.88.0 cargo check --locked --workspace --all-targets
   rustup run 1.88.0 cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
   ```

   These checks distinguish the existing 1.80 crates from the 1.88 agent requirement. The project still needs a policy decision between a unified 1.88 floor and documented per-crate floors.

9. **Face migration ground truth**

   Implement the importer and test stable identity mapping, duplicate names, renamed people, missing contacts, and ambiguous identifiers:

   ```sh
   cargo test --locked -p fotella-faces --test legacy_migration -- --nocapture
   ```

   A genuine the legacy photo manager face/contact dataset is required. Generating that ground truth requires running the legacy photo manager on a suitable host if no authentic artifact can be obtained. Until the importer exists, the mapping remains a design claim rather than relied-upon functionality.
hook: Stop
hook: Stop Completed
tokens used
45,872
## Ballot

### Item A: AGREE

I read “as delivered” as acceptance of the scoped implementation and its disclosed limitations. The coordinator independently established compilation, 96 passing tests, strict lint cleanliness, and API presence. That is enough to accept the round’s artifacts.

This vote does not validate:

- The thumbnail timings.
- Compatibility with genuine the legacy photo manager sidecars.
- Restart-persistent undo.
- Power-loss durability of the proposal queue.
- The face migration design.

The thumbnail deviations are technically defensible. Priority and cancellation matter for a scrolling grid, and retaining orientation handling avoids a known rendering defect. Their rationales still need behavioral tests. An explanation alone does not establish that the existing pool was unusable.

The MCP boundary is well chosen. Keeping confirmation and apply outside the exposed protocol materially limits an untrusted agent. Its security claim depends on proving that every exposed tool leaves the catalog unchanged.

The local manifests confirm the MSRV inconsistency: the [workspace manifest](/Users/josh/Github/fotella/Cargo.toml:28) declares 1.80 while [fotella-agent](/Users/josh/Github/fotella/crates/fotella-agent/Cargo.toml:6) declares 1.88.

### Item B: DISAGREE

Round 4 should begin with a trust-closure gate, followed by one editing-to-export vertical slice.

Sidecar compatibility and undo semantics directly underpin editing. EXIF orientation currently lives at the app layer. Inference: a future export path using `fotella-image` could produce incorrectly oriented output. Adding tuning maths, modern filters, export, and print at once would spread those unresolved contracts across more code.

After the gates below pass, I would implement one representative edit through preview, persistence, undo, and export. Exposure or crop would make a useful first slice. Modern filters and print can follow once that path is proven.

## Ranked trust checks

1. **Genuine the legacy photo manager sidecar interoperability**

   Obtain a sidecar written by the legacy photo manager. Add `legacy_real_sidecar_roundtrip` to the existing catalog integration tests, then run:

   ```sh
   cargo test --locked -p fotella-catalog --test catalog legacy_real_sidecar_roundtrip -- --exact --nocapture
   ```

   Require byte-identical no-op output, preservation of unknown keys and formatting, and a surgical removal that changes only the intended material.

   Code tests cannot fully settle interoperability. Original the legacy photo manager must write the fixture and reopen the Fotella-modified sidecar on a machine capable of running the legacy photo manager.

2. **Prune safety when storage is unavailable**

   Inference: a missing path could represent an offline volume rather than a deleted photo. The brief does not establish a root-availability guard.

   Add tests covering deleted files, unavailable roots, permission failures, symlinks, and transactional rollback:

   ```sh
   cargo test --locked -p fotella-catalog --test catalog prune_ -- --nocapture
   ```

   An unavailable or unreadable root must preserve catalog records. Only confirmed absences inside an available, explicitly scoped root should be pruned.

3. **Undo contract across restart**

   Decide whether “lossless undo” includes application restart. Then encode the ruling:

   ```sh
   cargo test --locked -p fotella-edit --test edit restart_undo_contract -- --exact --nocapture
   ```

   If restart undo is required, the disclosed implementation fails this gate until it has a durable journal. If undo is session-scoped, the test and UI contract must state that behavior explicitly.

4. **EXIF orientation through every image path**

   Use asymmetric fixtures for EXIF orientations 1 through 8 and compare exact output pixels:

   ```sh
   cargo test --locked -p fotella-image exif_orientation_matrix -- --nocapture
   cargo test --locked -p fotella-thumb --test pipeline exif_orientation_matrix -- --nocapture
   cargo test --locked -p fotella-app exif_orientation_matrix -- --nocapture
   ```

   The same canonical decode behavior should feed thumbnails, previews, and future exports. A native-app run displaying all eight fixtures is still needed to confirm rendering integration on the target host.

5. **MCP trust boundary and queue crash behavior**

   First exercise the real child process and current surface:

   ```sh
   cargo test --locked -p fotella-agent --test agent_surface -- --nocapture
   cargo test --locked -p fotella-agent --test stdio_transport -- --nocapture
   ```

   Require an exact tool list, rejection of confirmation and apply calls, malformed-message handling, clean EOF behavior, and an unchanged catalog after every exposed call.

   Add a process-level crash and concurrency target:

   ```sh
   cargo test --locked -p fotella-agent --test proposal_queue_crash -- --nocapture
   ```

   Kill writers at each persistence boundary and invoke two writers concurrently. Recovery must yield either the complete old queue or complete new queue, never truncated JSON or silently lost accepted proposals. Actual sudden-power-loss durability requires running the harness against the target filesystem, ideally with a VM or controlled power-failure setup.

6. **Thumbnail scheduling and cache recovery**

   Use a blocking fake decoder so ordering is deterministic:

   ```sh
   cargo test --locked -p fotella-app thumb_loader_ -- --nocapture
   cargo test --locked -p fotella-thumb --test pipeline cache_ -- --nocapture
   ```

   Prove newest-visible-first scheduling, skipping of scrolled-past work, bounded concurrency, corrupt-index recovery, corrupt-blob recovery, and correct index state around inserts 255 through 257.

7. **Thumbnail performance claim**

   Add a reproducible benchmark target, then run:

   ```sh
   cargo bench --locked -p fotella-app --bench thumb_loader
   ```

   Use a fixed representative corpus, a release build, at least 30 warm runs, and report median plus p95. Validate the uncached case separately by clearing Fotella’s cache between samples.

   The reported 83 to 100 ms figure cannot be settled from this brief. Confirming that exact figure requires the same host, corpus, build, and filesystem conditions used for the original measurement.

8. **Rust support floor**

   On CI images containing the named toolchains and Clippy component, run:

   ```sh
   rustup run 1.80.0 cargo check --locked --workspace --exclude fotella-agent --all-targets
   rustup run 1.88.0 cargo check --locked --workspace --all-targets
   rustup run 1.88.0 cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
   ```

   These checks distinguish the existing 1.80 crates from the 1.88 agent requirement. The project still needs a policy decision between a unified 1.88 floor and documented per-crate floors.

9. **Face migration ground truth**

   Implement the importer and test stable identity mapping, duplicate names, renamed people, missing contacts, and ambiguous identifiers:

   ```sh
   cargo test --locked -p fotella-faces --test legacy_migration -- --nocapture
   ```

   A genuine the legacy photo manager face/contact dataset is required. Generating that ground truth requires running the legacy photo manager on a suitable host if no authentic artifact can be obtained. Until the importer exists, the mapping remains a design claim rather than relied-upon functionality.

### Argon, Google frontier, reached through the Gemini web chat

---
type: review
date: 2026-10-16
---

# Fotella Council Round 3 Review and Round 4 Gate Assessment

## 1. Vote on Round 3 Outcome

**VOTE: DISAGREE (Conditional on Unverified Architectural Drift and Unreproduced Benchmarks)**

While the code compiles, lints cleanly, and passes 96 unit tests, accepting Round 3 as complete hides three structural defects that will compound if left behind:

1. **Silent Architectural Fork in Thumbnail Generation:** Claude Code bypassed both the existing worker pool and the workspace's thumbnail generator to work around FIFO scheduling and missing EXIF orientation. That means the workspace now carries dead or broken canonical infrastructure (a thumbnail generator that strips EXIF orientation and a worker pool unsuitable for UI cancellation) alongside a private replacement inside `fotella-ui` / `fotella-app`. A ratified multi-crate architecture cannot allow consumer crates to route around broken core crates instead of fixing them.
2. **Unverified Performance Claims:** The 83 to 100 ms warm thumbnail load time is entirely self-reported. Until the coordinator reproduces that timing via an automated benchmark or instrumented test run on the host, the performance gate is not closed.
3. ** Toolchain Floor Creep via MCP Dependency:** Accepting `fotella-agent` as-is implicitly accepts bumping the workspace MSRV from Rust 1.80 to 1.88 for a stdio JSON-RPC loop that requires almost no external dependencies.

---

## 2. Vote on Proposed Round 4 Scope (Build Step 3: Editing, Tuning Maths, Filters, Export, Print)

**VOTE: DISAGREE**

Advancing directly to pixel-level tuning maths, export pipelines, and print layouts right now builds high-complexity features on top of unverified foundations. Before or alongside any pixel math, Round 4 must first close the open verification debt:

1. **Ground-Truth Legacy Sidecar Capture:** Kiro has flagged twice that the lossless legacy sidecar parser/writer has never been tested against a real file written by the legacy photo manager 3.9. Since the legacy photo manager already runs under Wine on the host (proven in Iteration 1 when generating `.pmp` files), continuing to build legacy sidecar mutation features (`LosslessIni::remove` and `[fotella.edit:<file>]`) without a real legacy-app-generated fixture is an unnecessary risk.
2. **EXIF Orientation and Worker Pool Consolidation:** Export and editing pipelines depend heavily on authoritative EXIF orientation and background job scheduling. If `fotella-edit` and the exporter are built before unifying the thumbnail/image decode path and fixing LIFO/cancellation in the worker pool, Round 4 will create a third divergent image-loading path.
3. **Migration and Face Gate Stagnation:** Part 1 (library migration) and Part 2 (face-name mapping) remain unimplemented and unproven in code. Delaying them while building print and export leaves the core legacy-app-replacement promise unfulfilled.

---

## 3. Ranked Trust Checks Required Before Relying on Round 3

None of these checks can be settled by reading agent reports; each requires running commands on the host machine.

### Rank 1: Generate and Round-Trip a Real the legacy photo manager 3.9 legacy sidecar (Host Execution Required)
* **Why:** Settles Kiro's two-round warning and proves that `fotella-catalog`'s lossless parser and `fotella-edit`'s `[fotella.edit:<file>]` section do not corrupt or get wiped by real the legacy photo manager 3.9 sidecar expectations (such as line endings, section ordering, or encoding).
* **What to run on the host:**
  1. Run the legacy photo manager 3.9 under Wine against a disposable folder containing 3 JPEGs, apply a star, a caption, a crop, and a rotation in the legacy photo manager, and exit the legacy photo manager cleanly so it flushes legacy sidecar.
  2. Copy that real legacy sidecar into `fotella-catalog/tests/fixtures/real_legacy_39.ini`.
  3. Run a byte-exact round-trip test and an edit-injection test:
~~~bash
cargo test -p fotella-catalog --test real_ini_roundtrip
cargo test -p fotella-edit --test ini_persistence
~~~
  4. Re-open the legacy photo manager 3.9 under Wine against the folder after `fotella-edit` writes `[fotella.edit:<file>]` and confirm the legacy photo manager does not strip the section or fail to parse the file.

### Rank 2: Independent Reproduction of Thumbnail Cache Timings and Corruption Recovery (Host Execution Required)
* **Why:** Settles the self-reported 83 to 100 ms warm load vs. 1834 ms cold load, and verifies that "corrupt cache deleted and rebuilt" actually happens safely without panicking or deleting unrelated files.
* **What to run on the host:**
  1. Execute a release-mode timed harness or benchmark over a fixed corpus (inference: the test corpus used by Claude Code is on the host, but its image count and resolution are unknown to this council seat):
~~~bash
cargo test --release -p fotella-ui -p fotella-app -- --nocapture --ignored bench_thumb_cache
~~~
  2. Truncate or flip bytes in the generated cache index file (`dd if=/dev/urandom of=<cache_index_path> bs=64 count=1 conv=notrunc`) and re-run the loader test to verify clean rebuild and zero panics.

### Rank 3: Audit and Remediate the Bypassed Thumbnail Generator and Worker Pool (Source Inspection + Test Execution)
* **Why:** Verifies whether Claude Code left broken orientation handling in the lower crate and duplicated thread management in `fotella-ui`.
* **What to run on the host:**
  1. Locate all thread spawning and image decoding call sites across the workspace:
~~~bash
grep -rn "std::thread::spawn\|rayon\|image::\|exif" crates/
~~~
  2. Write a regression test using an EXIF-rotated JPEG (e.g., Orientation tag = 6, 90 degrees CW) against the canonical thumbnail generator crate, fix the orientation bug at the source, and add a LIFO/cancellation deque to the canonical worker pool so `fotella-ui` uses shared infrastructure.

### Rank 4: Verify Proposal Queue Atomic Rename Durability and ExplicitConfirmation Isolation (Source Inspection + Test Execution)
* **Why:** Confirms Codex's security and durability claims: that `ExplicitConfirmation` cannot be deserialized or constructed inside `fotella-agent`, and that the temp-file + sync + rename lives on the same filesystem mount (avoiding `EXDEV` cross-device rename failures if `/tmp` is `tmpfs` and the queue is on disk).
* **What to run on the host:**
~~~bash
grep -rn "ExplicitConfirmation" crates/
grep -rn "NamedTempFile\|persist\|sync_all\|rename" crates/fotella-agent/
~~~
  * Verify that the temporary file is created in the parent directory of `<proposals.json>`, not in the OS default `/tmp` directory (inference: creating temp files in `/tmp` and renaming across mount points is a common Rust bug when not using `tempfile::Builder::new().tempfile_in(parent_dir)`).

### Rank 5: Evaluate Necessity of the Rust 1.88 Toolchain Bump (Host Execution Required)
* **Why:** Determines whether the MCP dependency pulling MSRV to 1.88 is justified for a minimal stdio JSON-RPC server.
* **What to run on the host:**
~~~bash
cargo tree -p fotella-agent
~~~
  * Inspect the dependency tree of `fotella-agent`. Since MCP over stdio is just newline-delimited JSON-RPC 2.0 (`serde` + `serde_json` + `std::io::BufRead`), evaluate replacing the heavy MCP crate with a 150-line internal JSON-RPC handler if keeping the 1.80 toolchain floor matters.

---

## 4. Claims Presented as Settled That Are Actually Unsettled

1. **"Lossless legacy sidecar reader/writer" and "the legacy photo manager's own key grammar is never overwritten":**
   * **Reality:** Unsettled. It is only proven lossless against a synthetic fixture reconstructed from strings in the legacy app's executable. Furthermore, it is unproven how the legacy photo manager 3.9 behaves when it encounters an alien `[fotella.edit:<file>]` section during its own legacy sidecar rewrite cycle (inference: the legacy photo manager may either preserve unknown sections or garbage-collect sections that do not correspond to a filename on disk or a known `[.album:...]` header).
2. **"index flushed every 256 inserts, a corrupt cache deleted and rebuilt":**
   * **Reality:** Unsettled as a durability guarantee. Flushing the index only every 256 inserts means an application close or crash at insert 255 loses up to 255 cached entries or leaves orphan thumbnail blobs on disk that are unreferenced by the index unless a clean shutdown hook flushes the remainder.
3. **"The round is committed" as an indicator of integrated health:**
   * **Reality:** Ninety-six passing unit tests confirm that individual functions match their authors' assumptions, not that the crates integrate cleanly. Specifically, `fotella-ui` bypassing the workspace's thumbnail generator and worker pool proves that inter-crate contracts broke down during Round 3 and were worked around rather than resolved.
4. **"applied record carrying the previous value for lossless undo":**
   * **Reality:** Unsettled across sessions. Storing the seven edit parameters (`rotate`, `crop`, `straighten`, `exposure`, `contrast`, `white balance`, `saturation`) in `[fotella.edit:<file>]` persists the *current* parameter state, unless the legacy sidecar serialization explicitly writes the full undo stack. Whether lossless undo survives an application restart or only lives in memory is unspecified in the report.

