# Decisions

Each of these was decided deliberately, with the reasoning recorded. Several were decided by the council of
four agents that is building this, and required unanimous agreement.

## 1. The name is fotella

The product must not be called the legacy photo manager or anything derived from it. Four candidates were proposed; three were
rejected because the name was already taken on crates.io, which rules it out as a clean crate prefix
regardless of how well it reads. `stills` was the runner up and was rejected because in film and video a
still is a frame pulled from footage, which would mislead in a program that plays video.

Recorded against the choice: `fotella.com` and `fotella.org` belong to unrelated parties, so real
trademark clearance is needed before any public launch, and the compound has no inherent photographic
meaning so it has to be taught.

## 2. iced for the interface

Decided by measurement, not preference. Two toolkits were built against an identical 50,000-item workload on
the target machine. iced lost no frames and used 2.2 times less memory than egui under texture churn. egui
stays as the recorded fallback.

## 3. The grid is a single custom widget

The first implementation built a widget per visible cell and its frame pacing degraded at small zoom. The
rewrite draws the whole grid in one widget and culled to the viewport, which eliminated every interval over
25 milliseconds at the worst zoom level.

## 4. A custom sidecar writer, not an INI library

A generic INI library normalises formatting and discards keys it does not recognise. For someone's edit
history that is data loss. The sidecar is therefore modelled as ordered verbatim lines with typed access
layered on top, and the tests assert byte-exact round tripping.

## 5. SQLite is a rebuildable index, not the library

The photos and their sidecars are the truth. The index exists for query speed and may be deleted at any
time. This is why nothing irreplaceable is ever written to it.

## 6. Read the legacy photo manager's format, never write it

Reading a dead format is a migration path. Writing it is a commitment to it. `.pmp` write support is
deliberately out of scope.

## 7. The on-disk count is raw, proven not assumed

Settled against 25 real files written by the legacy photo manager itself, because a misread would silently double or halve
every column, and because the alternative was shipping a guess.

## 8. AI is additive and off by default

Cloud AI is off by default, consent is per category, spending has ceilings, credentials live in the macOS
keychain, and local models run first. AI output is a derived, attributed, expendable cache and never library
truth. Agents may read and propose; they may never act.

## 9. Cloud read sync is not promised

Google removed full-library read access to Google Photos in March 2025. Background full-library sync is
therefore impossible, and the design says so rather than promising it. Media the application itself created
remains accessible. Bulk ingest goes through the picker and an importer.

## 10. PhotoKit and iCloud are not filesystems

`opendal` covers Google Drive and applicable Synology backends. PhotoKit is a framework API rather than a
filesystem and iCloud needs native macOS interfaces, so those two get their own bridges rather than being
forced through a filesystem abstraction that does not fit them.
