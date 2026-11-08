# Wiki and front page: layout rule and publishing

Written 2026-11-07. This file is not a wiki page; it stays outside `docs/wiki/` so it is not published.

## What goes where

| Place | Holds | Test for a new item |
|---|---|---|
| `README.md` | What Fotella is, honest status, screenshots, build and run, the platform position, the guarantees in a few lines, links to documentation, licence pointers. | A first-time visitor needs it in the first two minutes, and it fits in a few lines or one table. |
| `docs/wiki/` (the Wiki) | How to use each feature, command-line reference, files Fotella writes, architecture summary, roadmap summary, FAQ, contributor pointers. | It needs more than about ten lines, or it is a how-to, a reference table or a list that will grow. |
| `docs/features.md` | The claim ledger: one statement per feature with source and test. The Wiki links to it rather than copying its evidence. | It is a claim that must be traceable to `path:line` and a test. |
| `docs/` (everything else) | Design plan, contracts, reviews, build reports, release records, decisions. | It records how or why something was decided or built. |

Rules:

1. A claim lives in one place. The README and the Wiki summarise `docs/features.md` and link to it.
2. The README never states a feature, platform or release the ledger does not.
3. The README carries no benchmark, download link, support tier or platform guarantee that is not backed at the head.
4. The Wiki is versioned in this repository under `docs/wiki/`. The GitHub Wiki is a published copy, never edited
   in the web interface.

## Publish to the GitHub Wiki

This step is a maintainer action. It was not performed.

The Wiki is a separate git repository, `https://github.com/joshuadsutcliff/Fotella.wiki.git`. It does not exist until
the first page is created.

1. In the repository settings, enable **Wikis**. For a private repository the Wiki follows the repository's access.
2. Create any first page in the web interface (for example `Home`, with the text `placeholder`) and save it. That
   creates the wiki repository.
3. Clone it, replace its content with the versioned pages, and rewrite the page links:

```sh
git clone https://github.com/joshuadsutcliff/Fotella.wiki.git /tmp/fotella-wiki
cd /tmp/fotella-wiki
git rm -q --ignore-unmatch '*.md'
cp /path/to/Fotella/docs/wiki/*.md .
# Pages link to each other as [text](Page-Name.md); the Wiki wants [text](Page-Name).
# Links to https:// URLs are left alone.
perl -pi -e 's/\]\(([A-Za-z0-9_-]+)\.md(#[^)]*)?\)/](\1\2)/g' *.md
git add -A
git commit -m "Publish wiki from docs/wiki at $(git -C /path/to/Fotella rev-parse --short HEAD)"
git push
```

4. Open the Wiki and check that `Home`, the sidebar and one link from each section resolve. `_Sidebar.md` becomes the
   sidebar on every page.

Notes:

- The link rewrite was tested on a copy of `docs/wiki/` on 2026-11-07: every page-to-page link lost its `.md`, and
  the 20 absolute URLs were unchanged. Pushing to the Wiki was not tried.
- A page named `Home` is the Wiki's front page. File names become page titles with hyphens shown as spaces.
- Re-publish after any change to `docs/wiki/`. There is no automation; if one is added later, it should run the same
  `perl` line and push only when the content changed.
- Wiki pages link to repository files with absolute `https://github.com/joshuadsutcliff/Fotella/blob/main/...` URLs,
  because a relative path breaks inside the Wiki. They resolve only while the repository is reachable by the reader.
  The repository is private at the time of writing.
