# Three OS CI gate review

Date: 2026-10-30  
Author: [codex 2026-10-30]

## Quota gate

At 2026-10-31 06:46:45 MDT, the recorded quota was 52% for five hours and 39% for seven days. The higher window was in the small-fan-out band.

```text
$ date '+%Y-%m-%d %H:%M:%S %Z'
2026-10-31 06:46:45 MDT
$ cat ~/.claude/enforcement/codex/state/codex-usage.json
{"five_hour": 52, "five_hour_resets_at": 1793411426, "seven_day": 39, "seven_day_resets_at": 1793776742, "plan_type": "plus", "captured_at": 1793399968}
```

## Workflow

The workflow runs for pushes and pull requests, with separately named macOS, Linux, and Windows jobs. Each job builds all workspace targets, then runs the workspace test suite, with a 45-minute timeout. It caches the Cargo registry, git checkouts, and `target`, keyed by runner OS, the installed Rust compiler, and `Cargo.lock`. The comments identify macOS as the 1.0 desktop development target and explain the ignored RAW corpus test and thumbnail benchmark. It sets no extra headless environment variables and does not enable ignored tests. See `.github/workflows/ci.yml:3-5,11-30,32-60`.

The repository's `rust-toolchain.toml:2` says `channel = "stable"`, which floats. `Cargo.toml:31` declares `rust-version = "1.89"`. CI therefore explicitly installs Rust 1.89 and keys the cache using the setup action's compiler output, as shown in `.github/workflows/ci.yml:35-54`. The local machine had rustc 1.99.1 and only its stable toolchain installed, so the local run did not validate the workflow's Rust 1.89 leg.

```text
$ rustc --version && rustup toolchain list
rustc 1.99.1 (58cf8f9c3 2026-10-13)
stable-aarch64-apple-darwin (active, default)
```

The workflow syntax and structure were checked with Ruby's YAML parser:

```text
$ ruby -e 'require "yaml"; w=YAML.load_file(".github/workflows/ci.yml"); j=w.fetch("jobs").fetch("build-and-test"); p({events: w.fetch("on").keys, matrix: j.dig("strategy","matrix","include").map { |x| x["os"] }, names: j.dig("strategy","matrix","include").map { |x| x["name"] }, timeout: j["timeout-minutes"], steps: j["steps"].map { |s| s["run"] || s["uses"] }, toolchain: j["steps"].find { |s| s["id"] == "toolchain" }.dig("with","toolchain")})'
{:events=>["push", "pull_request"], :matrix=>["macos-latest", "ubuntu-latest", "windows-latest"], :names=>["macOS build and tests", "Linux build and tests", "Windows build and tests"], :timeout=>45, :steps=>["actions/checkout@v7", "actions-rust-lang/setup-rust-toolchain@v2", "actions/cache@v6", "cargo build --workspace --all-targets", "cargo test --workspace"], :toolchain=>1.89}
$ exit status: 0
```

The action contracts were checked against [GitHub's workflow syntax](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax), [`actions/checkout` v7](https://github.com/actions/checkout), [`setup-rust-toolchain` v2](https://github.com/actions-rust-lang/setup-rust-toolchain), and [`actions/cache` v6](https://github.com/actions/cache).

## Local validation

The macOS leg's build and test commands were run in workflow order on this Mac. The build passed:

```text
$ cargo build --workspace --all-targets
   Finished `dev` profile [unoptimized + debuginfo] target(s) in 44.37s
$ exit status: 0
```

The full test command did not pass:

```text
$ cargo test --workspace
test carried_metadata_bomb_stays_within_budget ... FAILED
test hundred_megapixel_image_stays_within_budget ... FAILED
failures:
    carried_metadata_bomb_stays_within_budget
    hundred_megapixel_image_stays_within_budget
test result: FAILED. 6 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out
error: test failed, to rerun pass `-p fotella-edit --test increment7_budget`
$ exit status: 101
```

Each failing wrapper's child output ended with `time: sysctl kern.clockrate: Operation not permitted`; the child cases themselves printed `ok`. The same command output recorded the phase 0 integrity suite at 276.78s and the synthetic child at 174.3s. Those measurements support retaining the long suite in CI. The local result is not green, and because this machine used rustc 1.99.1 rather than the workflow's 1.89, equivalence to the pinned toolchain remains unproven.

Windows and Linux could not be exercised on this Mac. Their results, and the actual gate result, require a GitHub Actions run.

## Platform seam inventory

Source inspection found compile-time branches or platform-conditioned tests in the files below. The counterparts and stubs show that the branches are represented in source for the other targets. Source inspection does not prove those targets compile; only their hosted matrix jobs can do that.

| File and evidence | Seam and source-level counterpart status |
|---|---|
| `crates/fotella-core/src/performance.rs:69-73,239-243,295-317,359-382` | Windows file replacement and Windows/macOS/Linux settings and memory paths are separated by target conditions; a branch or fallback exists for each CI target. |
| `crates/fotella-core/src/panic_log.rs:73-89` | macOS, Windows, and other-platform log locations each have a source branch. |
| `crates/fotella-ui/src/surface.rs:110-137` | macOS probes displays; non-macOS targets compile the explicit unsupported probe and empty display-list stubs. |
| `crates/fotella-ui/src/gallery/desk.rs:22-95,130-171` | macOS and Linux Unix rename calls, a Windows API branch, and an unsupported-target fallback are present. Desk reveal/open and trash also have non-macOS behavior. |
| `crates/fotella-image/src/raw/isolated.rs:762-853` | macOS and Linux resident-memory readers exist. Windows compiles the `None` stub, so the worker RSS ceiling is not enforced there. |
| `crates/fotella-thumb/src/cache.rs:592-598,662-666` | Windows removes the destination before rename; the common rename path is present for all CI targets. |
| `crates/fotella-app/src/main.rs:531-547` | The cache path uses XDG when set, otherwise `~/Library/Caches` on macOS and `~/.cache` on other targets. Windows has a compile path, though the non-macOS HOME fallback needs runtime review. |
| `crates/fotella-edit/tests/increment7_budget.rs:180-188` | The RSS test invokes `/usr/bin/time`; macOS selects `-l`, other current targets select `-v`. The hard path requirement is not Windows-portable and is a likely Windows test failure, not a compile failure. |
| `crates/fotella-ui/src/gallery/commands.rs:18-21` | The shortcut label selects Cmd on macOS and Ctrl on other targets. |
| `crates/fotella-ui/tests/backend_report.rs:45-50` | GPU initialization fails the test on macOS and returns an error on other targets; both branches compile from the shared function. |
| `crates/fotella-gpu/tests/cost_model.rs:70-76` | GPU absence fails on macOS and prints a no-GPU message elsewhere; both branches compile. |
| `crates/fotella-gpu/tests/parity.rs:24-32` | GPU absence panics on macOS and returns `None` on other targets; both branches compile. |
| `crates/fotella-gpu/tests/gpu_memory.rs:39-50` | The Metal measurement test is ignored outside macOS and its Metal module is macOS-only; the other targets compile the conditional test configuration. |
| `crates/fotella-image/tests/raw_worker.rs:300-308` | The worker memory-ceiling test is compiled only for macOS and Linux. Windows has no counterpart for this test. |
| `crates/fotella-image/tests/display_transform.rs:364-368` | The live display-profile test is ignored outside macOS because the other targets lack the display profile adapter; the test remains in the conditional suite. |
| `crates/fotella-image/src/display.rs:51-59,142-164,923-924` | macOS has ColorSync; Windows and Linux select explicit unsupported adapter values, and the ColorSync module is excluded there. |
| `crates/fotella-image/examples/measure-decoder-rss.rs:384-448,552-565,776-835` | macOS and Linux have RSS sampling and time-output parsing. Other targets compile fallback implementations, including Windows, where RSS measurements return defaults and pressure sampling returns `None`. |

Additional runtime risks remain visible in the seams. The Windows raw-worker RSS ceiling is a stub. `increment7_budget` requires `/usr/bin/time`, which Windows is unlikely to provide. The app cache path's non-macOS HOME fallback writes under `.cache`, which needs Windows runtime review. These are source-based risks, not confirmed Windows failures.

## Ignored tests

The source scan found these ignore declarations. The brief calls out the corpus test and benchmark; the repository also contains platform-conditional ignores and other opt-in tests. CI leaves all of them ignored because it runs `cargo test --workspace` without `--include-ignored`.

- `crates/fotella-app/src/raw.rs:375-377`: RAW corpus test needs `FOTELLA_RAW_CORPUS`.
- `crates/fotella-app/src/thumb_bench.rs:84-86`: thumbnail benchmark.
- `crates/fotella-image/tests/raw_worker.rs:339-342`: isolation-cost measurement.
- `crates/fotella-app/tests/display_e2e.rs:88-91`: requires a window server and display.
- `crates/fotella-image/tests/display_transform.rs:364-368`: ignored outside macOS because its live profile arm needs an adapter.
- `crates/fotella-gpu/tests/gpu_memory.rs:39-46`: ignored outside macOS because it reads Metal allocations.
- `crates/fotella-edit/tests/increment6_float_reference.rs:862`: unreachable synthetic API case.

## Gate condition

The workflow must be pushed to GitHub and all three matrix jobs must complete successfully for the three-OS gate to have run. [codex 2026-10-30]

## Toolchain correction [codex 2026-10-31]

Run 41208904897 failed on Linux, macOS, and Windows at `Build all workspace targets`; tests did not run. The macOS compiler diagnostic identified the dependency floor:

```text
error: rustc 1.89.0 is not supported by the following packages:
  ecolor@0.37.0 requires rustc 1.95
  eframe@0.37.0 requires rustc 1.95
  egui@0.37.0 requires rustc 1.95
  egui-wgpu@0.37.0 requires rustc 1.95
  egui-winit@0.37.0 requires rustc 1.95
  egui_system_font_provider@0.37.0 requires rustc 1.95
  emath@0.37.0 requires rustc 1.95
  epaint@0.37.0 requires rustc 1.95
  epaint_default_fonts@0.37.0 requires rustc 1.95
```

CI now pins Rust 1.95 and the workspace `rust-version` is 1.95. This matches the reported egui 0.37 floor. The explicit version avoids having the CI compiler move when `rust-toolchain.toml` follows stable, and requires deliberate maintenance as dependencies change. `rust-toolchain.toml` remains on stable for local development. The cache key still uses `steps.toolchain.outputs.cachekey`, which the setup action derives from the installed compiler. See `.github/workflows/ci.yml:37-53` and `Cargo.toml:29-31`. Cargo documents `rust-version` as the package's supported toolchain version: [Cargo Book, Rust version](https://doc.rust-lang.org/cargo/reference/rust-version.html). The action documents its compiler-derived `cachekey`: [setup-rust-toolchain v2 action metadata](https://github.com/actions-rust-lang/setup-rust-toolchain/blob/v2/action.yml).

The quota snapshot captured at 2026-10-31 13:19:33 UTC reported 39% for the five-hour window and 45% for the seven-day window.

Rust 1.95 installation first hit a sandbox denial while creating a temp file:

```text
error: could not create temp file /Users/josh/.rustup/tmp/d7chathz6moyja7w_file: Operation not permitted (os error 1)
```

The standard escalation path installed `1.95-aarch64-apple-darwin`, reporting `rustc 1.95.0 (59807616e 2026-04-14)`. An initial build invocation also hit a sandbox denial: `error: could not remove 'setup' file: '/Users/josh/.cargo/bin/rustup-init': Operation not permitted (os error 1)`. The escalated command completed:

```text
$ rustup toolchain install 1.95
1.95-aarch64-apple-darwin installed - rustc 1.95.0 (59807616e 2026-04-14)
$ cargo +1.95 build --workspace --all-targets
Finished `dev` profile [unoptimized + debuginfo] target(s) in 5m 53s
$ exit status: 0
```

The first sandboxed test invocation reached `fotella-gpu --test cost_model` and exited 101 with `no GPU adapter: No suitable graphics adapter found; noop support not compiled in, vulkan support not compiled in, metal found no adapters, dx12 support not compiled in, gl support not compiled in, webgpu support not compiled in: a failure on macOS, not a skip`. That result did not establish the host result. I reran the exact command pair with standard escalation, build first and test second. The repeated build passed from cache in 0.78s. The workspace test command completed with exit status 0:

```text
$ cargo +1.95 build --workspace --all-targets
Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.78s
$ exit status: 0
$ cargo +1.95 test --workspace
test measure_cost_model ... ok
test measured_gpu_allocation_stays_within_the_charged_estimate_on_metal ... ok
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 370.44s
test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 292.06s
$ exit status: 0
```

The two suite summaries shown are increment 7 budget and phase 0 integrity. The full workspace test run passed; default ignored-test behavior remained in effect, including the ignored corpus and benchmark tests.

The escalated macOS build and test commands pass under Rust 1.95, including the Metal tests. The compiler-floor issue is resolved locally. The next hosted run should pass the former compiler-floor failure; Linux and Windows results and the new hosted matrix run remain unverified. [codex 2026-10-31]
