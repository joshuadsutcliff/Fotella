# Roadmap

The authoritative lists are [docs/TODO.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/TODO.md) and
the [release records](https://github.com/joshuadsutcliff/Fotella/tree/main/docs/releases). This page summarises
them as of 2026-11-07. Dates are not promised. `docs/TODO.md` was last changed on 2026-11-01 and lags the code, so
some open items below may be partly built: captions already save from the Edit screen, and stars, virtual albums and
import from mounted volumes are wired. [Library and Albums](Library-and-Albums.md) says what works.

## 1.0 (unreleased)

Open items tagged 1.0 in `docs/TODO.md` include:

- An installable macOS artifact: an `.app` in a disk image, ad-hoc signed, with the RAW worker and clean-machine
  install evidence (`docs/TODO.md:13`). The same plan names a Windows MSI, a Linux AppImage and a `.deb`
  (`docs/releases/1.0-release-ledger.md`). A first macOS disk image, ad-hoc signed and not notarised, has been built on the development machine for the release checks; it has not passed them and is not published. The Windows and Linux packages are not built.
- CI on every push on three operating systems with `cargo deny` (`docs/TODO.md:11`).
- Colour-managed RAW decode (`docs/TODO.md:130`).
- Inline rename and caption editing, keyboard star ratings (`docs/TODO.md:60`, `:61`).
- Accessibility: high contrast, text scaling, labels, roles and focus order (`docs/TODO.md:82-85`). Reduce motion
  and follow system appearance are already in Settings.
- GPU execution in the preview. The CPU/GPU choice and the per-node report exist; the preview keeps GPU kernels off
  until their memory is accounted for.
- Cancellable operations and a responsive window during the initial scan (`docs/TODO.md:87-88`).

## 1.0.1

Packaging release: Developer ID signing, notarisation, Authenticode and Flatpak, plus Windows and Linux display
probing and live passes (`docs/TODO.md:14-16` for Authenticode; Flatpak is named only in `docs/features.md:220`).

## 1.1

iOS Live Photos. A Live Photo is a still (HEIC or JPEG) paired with a short QuickTime movie. Neither half displays
today: HEIC is recognised and not decoded, and the video crate has no decoder. The prerequisites, in order, are
HEIC decode with its licence gate settled, a video and frame decoder, pairing by content identifier, and a
decision on how an incomplete pair appears. Full text: `docs/features.md`, "Planned for 1.1".

## Later

Face recognition and people, maps and places, and the optional AI layer are
deferred or gated. The face work needs a signed consent and rights record before any face corpus is used
(`docs/releases/1.0-release-ledger.md`). Trademark clearance for the name is open and external.
