# Command Line

`fotella --help` prints the usage line. This page groups what it lists. The usage text lives at
`crates/fotella-app/src/main.rs` (`USAGE`).

```
fotella [<folder>|<photo>] [--version|-V] [--print-capabilities] [--mcp-tools] [--log-file <file>]
        [--update-helper --wait-pid <pid> --installer <file.msi> --minisig <file> --relaunch <exe>]
        [--index <file.sqlite>] [--thumbs <dir>] [--workers <n>] [--smoke] [--album-check]
        [--prefs <file>] [--settings <file.json>] [--window <W>x<H>] [--edit-script <steps>]
```

| Argument | Effect |
|---|---|
| `<folder>` | Adds the folder to the library, opens the window and scans. |
| `<photo>` | Opens the photo's folder with the photo selected and the chromeless viewer on it. Escape returns to the library. |
| none | Opens the folders already in the library, or your Pictures folder, or your home folder. |
| `--version`, `-V` | Prints the version, for example `fotella 1.1.0`, and exits without a window. |
| `--help`, `-h` | Prints the usage line and exits. |
| `--print-capabilities` | Prints the platform capability report and exits without a window. |
| `--mcp-tools` | Prints the tool list of the MCP agent, which is not in the installers. |
| `--log-file <file>` | Copies all output to the file. Meant for a Windows build that has no console. |
| `--update-helper ...` | Used by the Windows updater to install a downloaded `.msi` and start the new version. You do not run it by hand. See [Updates](Updates.md). |
| `--index`, `--thumbs`, `--settings` | Override where the index, thumbnail cache and settings live. |
| `--prefs` | The file that holds presentation and session settings (theme, reduce motion, window layout). A `theme.toml` beside it is read as a colour overlay. Defaults to the `--settings` file. |
| `--workers <n>` | Overrides the settings file's decode thread count for one run. |
| `--window <W>x<H>` | Sets the window size. It must be at least 320x240. |
| `--album-check` | Runs without a window. It exports the whole album twice and fails if an export was ever re-indexed. |
| `--smoke` | Runs the gallery in smoke mode. A smoke or scripted run does not restore the saved session. |
| `--edit-script <steps>` | A comma-separated list of steps that drive the interface, used for tests and screenshots. |

## The edit script

The script steps include `open=<n>`, `tab=basic|tuning|effects`, `effect=<name>`, `menu=<name>`, `wait=<ms>`,
`screenshot=<file.png>` and edit amounts such as `exposure=<stops>`. The full vocabulary is the parser at
`crates/fotella-ui/src/edit.rs` (`EditStep::parse_script`), and the `--help` text of an older build can lag it. The
`screenshot=` step saves the frame the window just rendered, window content only.
[assets/screenshots/README.md](../../assets/screenshots/README.md)
records how each wiki screenshot was made.

Indices count in the gallery's order: the newest folder's photos first, and for one folder, file name order.
