# FAQ

**Is there a download?** No. Fotella is unreleased and nothing is published. A first macOS disk image, ad-hoc signed and not notarised, exists on the development machine for the release checks; it has not passed them. Windows and Linux packages are not built. Build from source: see
[Getting Started](Getting-Started.md).

**Does it send anything over the network?** A search of `crates/fotella-app` and `crates/fotella-ui` for HTTP and
socket clients (`reqwest`, `ureq`, `hyper`, `TcpStream`, `http::`) found no match on 2026-11-07. Menu items that
would need a web service, such as upload and e-mail, are drawn disabled. The search covers those two crates only.
See [SECURITY.md](https://github.com/joshuadsutcliff/Fotella/blob/main/SECURITY.md).

**Will it change my original photos?** Editing does not rewrite the original file; edits are data in a sidecar. The
commands that do move or remove an original are the ones you run on purpose. See
[Files Fotella Writes](Files-Fotella-Writes.md).

**Why is a menu item greyed out?** Many legacy-style controls have no engine behind them yet. They are drawn
disabled, and the reason shows on hover.

**Does it work on Windows or Linux?** The test suite passes on both; no one has checked what the window draws on either; on Windows a window opened once, on 2026-11-02, and on Linux none has opened. See
[Status and Platforms](Status-and-Platforms.md).

**Can I open HEIC or iPhone Live Photos?** Not at this head. HEIC is recognised and not decoded, and video has no
decoder. Live Photos are planned for 1.1 (see [Roadmap](Roadmap.md)).

**Is there a dark theme?** Yes. Settings offers Follow system, Classic Light, Dark, Pro grey and OLED Black, and a
`theme.toml` beside the settings file can override colours
(`crates/fotella-ui/src/theme.rs:48-97`).

**Is this a Lightroom replacement?** No. It does not aim to be one.

**Where do I report a security problem?** Privately, as [SECURITY.md](https://github.com/joshuadsutcliff/Fotella/blob/main/SECURITY.md) describes. Do not open a public issue.
