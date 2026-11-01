# How this is being built

Unusually, this project is being built by a council of four AI agents working in parallel, coordinated by a
fifth, and reviewed by the person who owns it. The method is worth documenting because it produced real
corrections, and because the failure modes are visible in the record.

## The council

Four agents, each with a different strength, work separate workstreams at the same time.

- **Claude Code** has the strongest judgement on architecture and interface, and is the librarian of the
  design.
- **Codex** carries the most reliable long-running execution.
- **Kiro CLI** is the planner, and writes the specifications.
- **Antigravity** investigates and prototypes. It is best-effort and never a gate.

## The rules that make it work

**One writer per file.** Each agent owns a set of crates. No two agents edit the same file in the same
round. This is what makes parallel work possible without merge conflicts.

**Unanimity before building.** The design was ratified only after all four agents voted on the identical
text, and it took three rounds. Dissent had to name a section and a remedy.

**Evidence or it did not happen.** Every claim in a report carries the command that produced it. A
performance number without a benchmark is not accepted.

**Failures are reported.** A workstream that could not be completed is written down as a finding, not
quietly dropped.

## What the method caught

Three things worth recording, because they are the argument for the method.

**A wrong number corrected by its own author.** The effort estimate was too low because it predated
subsystems that were later added to scope. Two agents independently identified the error, and the agent that
originally produced the figure corrected it and said so plainly.

**A guess replaced by a measurement.** The single most dangerous unknown in the legacy format was whether an
element count was stored raw or shifted, because misreading it would silently corrupt every imported column.
Rather than choosing the more likely reading, the legacy photo manager was run against a disposable folder and the real files
were inspected. The answer was unambiguous.

**A fix applied in one place and not its counterpart.** During ratification, a correction was made to a
sentence but not to the matching sentence elsewhere in the document, leaving the text self-contradictory.
Two agents independently caught it, and it was the reason the vote had to be repeated on the final text.

## Known limitations of the method

- An agent cannot verify its own work perfectly, and self-reports have been wrong. Claims about external
  state are checked by the coordinator rather than trusted.
- Antigravity is a rate-limited subscription and has gone offline mid-round, so no critical path may depend
  on it.
- Coordination overhead is real. Four agents on four crates is efficient; four agents editing one file would
  be slower than one agent.
