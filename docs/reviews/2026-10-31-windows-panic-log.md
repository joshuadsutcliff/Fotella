# Windows panic-log test contract, 2026-10-31

The test now requires exactly two panic records, the panic message, the
compiler-spelled test file and panic line, a backtrace section, and the
cannot-unwind record at `crates/fotella-core/tests/panic_log.rs`. The raising
location is constructed with `file!()` and `PANIC_LINE`, so the expected path
uses the host's native spelling. The resolved user-frame symbol remains a
stronger assertion on non-Windows hosts, where the local output provides it.

The hosted Windows failure in
`Areas/Work/Projects/Fotella/raw/2026-10-31-Panic-Log-Windows-Brief.md`
records the message and exact raising location as
`crates\fotella-core\tests\panic_log.rs:15:5`, followed by a `backtrace:`
section and `0: std::backtrace_rs::backtrace::win64::trace`. The same evidence
reports that the user-frame symbol is absent on that runner. This is why the
test requires the backtrace section on every host and conditions the stronger
symbol assertion on non-Windows output. A hosted Windows rerun is still needed
to confirm the revised Windows arm.

[codex 2026-10-31]
