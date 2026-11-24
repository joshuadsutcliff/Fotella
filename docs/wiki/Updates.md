# Updates

Fotella 1.1.0 can update itself. Versions 1.0.2 and earlier have no updater, so install 1.1.0 by hand once.

## Check for updates

- **Help > Check for Updates...** runs a check on demand.
- **Settings > Updates** has the same button and a checkbox, "Check for updates on launch".
- By default Fotella checks once a day at launch. Clear the checkbox to switch the launch check off.

## How an update is trusted

Fotella reads a `latest.json` feed from the release assets of the `fotella-releases` repository. The feed and each
download are checked with a minisign signature against a public key built into the app. Fotella installs nothing that
fails the check. This holds on every system, including the Windows and Linux builds that carry no publisher signature.

## When Fotella cannot install it

If the install cannot update itself, for example a system package or an unknown install type, Fotella shows a notice
with a link to the release page. You then download the new version by hand.

## The only network use

The update check is the only thing in the app that uses the network. Online album and upload commands are drawn
disabled with the reason "fotella has no web services".

## Testing against another feed

Set the `FOTELLA_UPDATE_FEED` environment variable to a feed URL. Fotella accepts `https` URLs, and `http` only for
loopback hosts such as localhost.

Related pages: [Getting Started](Getting-Started.md), [Status and Platforms](Status-and-Platforms.md), [FAQ](FAQ.md).
