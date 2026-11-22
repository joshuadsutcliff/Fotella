use std::path::PathBuf;

use update_feed::{build_feed, read_notes, Config};

const USAGE: &str = "usage: update-feed --assets-dir D --version V --notes-file F \
--base-url U --secret-key-file K --out-dir O";

fn parse() -> Result<(Config, PathBuf), String> {
    let mut m = std::collections::HashMap::new();
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let name = flag
            .strip_prefix("--")
            .ok_or(format!("unexpected argument {flag}"))?;
        let val = it.next().ok_or(format!("missing value for {flag}"))?;
        m.insert(name.to_string(), val);
    }
    let mut get = |k: &str| m.remove(k).ok_or(format!("missing --{k}"));
    let cfg = Config {
        assets_dir: get("assets-dir")?.into(),
        version: get("version")?,
        notes: String::new(),
        base_url: get("base-url")?,
        secret_key_file: get("secret-key-file")?.into(),
        out_dir: get("out-dir")?.into(),
    };
    let notes_file = get("notes-file")?.into();
    if let Some(extra) = m.keys().next() {
        return Err(format!("unknown option --{extra}"));
    }
    Ok((cfg, notes_file))
}

fn main() {
    let (mut cfg, notes_file) = match parse() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("error: {e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    cfg.notes = match read_notes(&notes_file) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("error: cannot read notes file: {e}");
            std::process::exit(1);
        }
    };
    match build_feed(&cfg) {
        Ok(n) => println!("signed {n} assets, wrote latest.json"),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}
