//! Export as HTML Page (Picasa's "Export as HTML Page" wizard step).
//!
//! Picasa has six HTML templates plus "XML Code". Fotella implements two
//! simple ones, [`HtmlTemplate::Grid`] (a thumbnail grid whose thumbnails open
//! one page per photo) and [`HtmlTemplate::Slideshow`] (one photo per page with
//! previous and next links). The other Picasa templates are not built.
//!
//! The site is `index.html`, `target<N>.html` for photo N (0-based),
//! `style.css`, `images/<name>` and `thumbnails/<name>`. Picasa also writes a
//! `.picasa.ini` with `P2category`; Fotella does not. All links are relative
//! and the pages load no external resource (no script, font or remote image).
//!
//! This module writes the pages and the stylesheet. The caller renders the
//! photos and writes `images/` and `thumbnails/` (see [`thumbnail_dimensions`]).
//! No file is ever replaced: every file is created exclusively.

use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use crate::ExportError;

/// The image-size presets, long edge in pixels. 640 is the default.
pub const HTML_SIZES: [u32; 5] = [320, 480, 640, 800, 1024];
/// The default entry of [`HTML_SIZES`].
pub const DEFAULT_HTML_SIZE: u32 = 640;
/// The thumbnail box, width and height. A thumbnail is the photo scaled to fit
/// inside this box, keeping its aspect ratio, and never scaled up.
pub const THUMBNAIL_BOX: (u32, u32) = (154, 118);

/// Which page layout to write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HtmlTemplate {
    /// `index.html` is a grid of thumbnails; each links to its photo's page.
    Grid,
    /// As the grid, and each photo's page links to the previous and next
    /// photo and back to the index.
    Slideshow,
}

impl HtmlTemplate {
    /// Every template, for the dialog.
    pub const ALL: [HtmlTemplate; 2] = [HtmlTemplate::Grid, HtmlTemplate::Slideshow];

    /// The template's name in the dialog.
    pub fn label(self) -> &'static str {
        match self {
            HtmlTemplate::Grid => "Thumbnail grid",
            HtmlTemplate::Slideshow => "Slideshow",
        }
    }
}

/// One photo of the site. The image and thumbnail files named by `file` must
/// already be in `images/` and `thumbnails/`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HtmlEntry {
    /// The file name in `images/` and `thumbnails/`, for example `a.jpg`.
    pub file: String,
    /// The caption shown under the photo. Plain text; it is escaped.
    pub caption: String,
    /// The size of the file in `images/`.
    pub size: (u32, u32),
    /// The size of the file in `thumbnails/`.
    pub thumbnail: (u32, u32),
}

/// The size a `width` x `height` photo gets as a thumbnail: scaled to fit
/// inside [`THUMBNAIL_BOX`] (154x118), aspect ratio kept, rounded to the
/// nearest pixel, at least 1, and never larger than the photo. A 1024x768
/// photo gives 154x116 (115.5 rounds up); Picasa's 154x118 for that photo is
/// not matched, because 154x118 is not 4:3.
pub fn thumbnail_dimensions(width: u32, height: u32) -> (u32, u32) {
    let (bw, bh) = (u64::from(THUMBNAIL_BOX.0), u64::from(THUMBNAIL_BOX.1));
    let (w, h) = (u64::from(width), u64::from(height));
    if w == 0 || h == 0 || (w <= bw && h <= bh) {
        return (width, height);
    }
    // Width-bound when bw/w <= bh/h, i.e. bw*h <= bh*w.
    let (tw, th) = if bw * h <= bh * w {
        (bw, ((h * bw + w / 2) / w).max(1))
    } else {
        (((w * bh + h / 2) / h).max(1), bh)
    };
    (tw as u32, th as u32)
}

/// Escape `text` for an HTML text node or a double-quoted attribute.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Percent-encode a file name for a relative URL.
fn url(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

const STYLE: &str = "\
body { font-family: sans-serif; background: #222; color: #ddd; margin: 0; padding: 16px; text-align: center; }
h1 { font-size: 20px; font-weight: normal; }
a { color: #9cf; text-decoration: none; }
.grid { display: flex; flex-wrap: wrap; justify-content: center; gap: 12px; }
.cell { width: 170px; }
.cell img { border: 1px solid #555; }
.caption { font-size: 12px; margin-top: 4px; }
.nav { margin: 12px 0; }
.photo img { max-width: 100%; height: auto; border: 1px solid #555; }
";

fn page(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<title>{t}</title>\n\
         <link rel=\"stylesheet\" href=\"style.css\">\n</head>\n<body>\n{body}</body>\n</html>\n",
        t = escape(title)
    )
}

fn index_page(title: &str, entries: &[HtmlEntry]) -> String {
    let mut body = format!("<h1>{}</h1>\n<div class=\"grid\">\n", escape(title));
    for (n, e) in entries.iter().enumerate() {
        let _ = writeln!(
            body,
            "<div class=\"cell\"><a href=\"target{n}.html\"><img src=\"thumbnails/{f}\" \
             width=\"{w}\" height=\"{h}\" alt=\"{c}\"></a><div class=\"caption\">{c}</div></div>",
            f = url(&e.file),
            w = e.thumbnail.0,
            h = e.thumbnail.1,
            c = escape(&e.caption),
        );
    }
    body.push_str("</div>\n");
    page(title, &body)
}

fn target_page(title: &str, template: HtmlTemplate, n: usize, entries: &[HtmlEntry]) -> String {
    let e = &entries[n];
    let mut body = format!("<h1>{}</h1>\n", escape(title));
    let mut nav = String::from("<div class=\"nav\">");
    if template == HtmlTemplate::Slideshow {
        if n > 0 {
            let _ = write!(
                nav,
                "<a class=\"prev\" href=\"target{}.html\">&lt; Previous</a> | ",
                n - 1
            );
        }
        nav.push_str("<a class=\"up\" href=\"index.html\">Index</a>");
        if n + 1 < entries.len() {
            let _ = write!(
                nav,
                " | <a class=\"next\" href=\"target{}.html\">Next &gt;</a>",
                n + 1
            );
        }
    } else {
        nav.push_str("<a class=\"up\" href=\"index.html\">Back to index</a>");
    }
    nav.push_str("</div>\n");
    body.push_str(&nav);
    let _ = writeln!(
        body,
        "<div class=\"photo\"><img src=\"images/{f}\" width=\"{w}\" height=\"{h}\" alt=\"{c}\">\
         <div class=\"caption\">{c}</div></div>",
        f = url(&e.file),
        w = e.size.0,
        h = e.size.1,
        c = escape(&e.caption),
    );
    page(&format!("{title} - {}", e.caption), &body)
}

fn create(path: &Path, contents: &str) -> Result<(), ExportError> {
    let io = |source| ExportError::Io {
        path: path.to_owned(),
        source,
    };
    let mut file = match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(ExportError::DestinationExists {
                path: path.to_owned(),
            })
        }
        Err(e) => return Err(io(e)),
    };
    file.write_all(contents.as_bytes()).map_err(io)?;
    file.sync_all().map_err(io)
}

/// Write `index.html`, `target0.html` ... and `style.css` into `dir`, which
/// must exist. Every file is created new; one that already exists is an
/// [`ExportError::DestinationExists`] and is left as it was. All text is
/// HTML-escaped.
pub fn write_site(
    dir: &Path,
    title: &str,
    template: HtmlTemplate,
    entries: &[HtmlEntry],
) -> Result<(), ExportError> {
    create(&dir.join("style.css"), STYLE)?;
    create(&dir.join("index.html"), &index_page(title, entries))?;
    for n in 0..entries.len() {
        create(
            &dir.join(format!("target{n}.html")),
            &target_page(title, template, n, entries),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(file: &str, caption: &str) -> HtmlEntry {
        HtmlEntry {
            file: file.into(),
            caption: caption.into(),
            size: (640, 480),
            thumbnail: (154, 116),
        }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("fx-html-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn thumbnail_fits_the_box_and_never_scales_up() {
        assert_eq!(thumbnail_dimensions(1024, 768), (154, 116));
        assert_eq!(thumbnail_dimensions(768, 1024), (89, 118));
        assert_eq!(thumbnail_dimensions(100, 50), (100, 50));
        assert_eq!(thumbnail_dimensions(4000, 100), (154, 4));
    }

    #[test]
    fn site_files_link_each_other_and_escape_text() {
        let d = dir("site");
        let entries = [entry("a b.jpg", "<b>&"), entry("c.jpg", "plain")];
        write_site(&d, "T\"<i>", HtmlTemplate::Grid, &entries).unwrap();
        let index = std::fs::read_to_string(d.join("index.html")).unwrap();
        assert!(index.contains("href=\"target0.html\"") && index.contains("href=\"target1.html\""));
        assert!(index.contains("src=\"thumbnails/a%20b.jpg\""));
        assert!(index.contains("&lt;b&gt;&amp;"), "{index}");
        assert!(!index.contains("<b>&"), "the caption must not appear raw");
        assert!(index.contains("<title>T&quot;&lt;i&gt;</title>"));
        assert!(
            !index.contains("http://") && !index.contains("https://") && !index.contains("<script")
        );
        let t0 = std::fs::read_to_string(d.join("target0.html")).unwrap();
        assert!(t0.contains("src=\"images/a%20b.jpg\"") && t0.contains("&lt;b&gt;&amp;"));
        assert!(
            !t0.contains("class=\"prev\"") && !t0.contains("class=\"next\""),
            "grid has no prev/next"
        );
        assert!(std::fs::metadata(d.join("style.css")).unwrap().len() > 0);
        assert!(!d.join(".picasa.ini").exists());
    }

    #[test]
    fn slideshow_pages_link_previous_and_next() {
        let d = dir("slides");
        let entries = [
            entry("a.jpg", "a"),
            entry("b.jpg", "b"),
            entry("c.jpg", "c"),
        ];
        write_site(&d, "S", HtmlTemplate::Slideshow, &entries).unwrap();
        let read = |n: usize| std::fs::read_to_string(d.join(format!("target{n}.html"))).unwrap();
        let (t0, t1, t2) = (read(0), read(1), read(2));
        assert!(
            !t0.contains("class=\"prev\"") && t0.contains("class=\"next\" href=\"target1.html\"")
        );
        assert!(
            t1.contains("class=\"prev\" href=\"target0.html\"")
                && t1.contains("class=\"next\" href=\"target2.html\"")
        );
        assert!(
            t2.contains("class=\"prev\" href=\"target1.html\"") && !t2.contains("class=\"next\"")
        );
        assert!(t1.contains("href=\"index.html\""));
    }

    #[test]
    fn write_site_never_replaces_a_file() {
        let d = dir("keep");
        std::fs::write(d.join("index.html"), b"mine").unwrap();
        let err = write_site(&d, "T", HtmlTemplate::Grid, &[entry("a.jpg", "a")]).unwrap_err();
        assert!(matches!(err, ExportError::DestinationExists { .. }));
        assert_eq!(std::fs::read(d.join("index.html")).unwrap(), b"mine");
    }
}
