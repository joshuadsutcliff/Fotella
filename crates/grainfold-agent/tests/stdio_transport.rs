use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use grainfold_catalog::CatalogIndex;

struct ScratchDirectory(PathBuf);

impl ScratchDirectory {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "grainfold-agent-stdio-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn executable_speaks_mcp_over_stdio() {
    let directory = ScratchDirectory::new();
    let catalog_path = directory.0.join("catalog.sqlite3");
    let queue_path = directory.0.join("proposals.json");
    drop(CatalogIndex::open(&catalog_path).unwrap());

    let mut child = Command::new(env!("CARGO_BIN_EXE_grainfold-agent"))
        .arg(&catalog_path)
        .arg(&queue_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());

    write_json_line(
        &mut input,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"grainfold-test","version":"0.1.0"}}}"#,
    );
    input.flush().unwrap();
    let initialized = read_json_line(&mut output);
    assert_eq!(initialized["id"], 1);
    assert_eq!(
        initialized["result"]["serverInfo"]["name"],
        "grainfold-agent"
    );

    write_json_line(
        &mut input,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    );
    write_json_line(
        &mut input,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
    );
    input.flush().unwrap();
    let tools = read_json_line(&mut output);
    assert_eq!(tools["id"], 2);
    let names: Vec<_> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 5);
    assert!(names.contains(&"grainfold.propose_change"));

    drop(input);
    let status = child.wait().unwrap();
    if !status.success() {
        let mut stderr = child.stderr.take().unwrap();
        let mut message = String::new();
        stderr.read_to_string(&mut message).unwrap();
        panic!("stdio server exited with {status}: {message}");
    }
}

fn read_json_line(reader: &mut impl BufRead) -> serde_json::Value {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(!line.is_empty(), "stdio server closed before replying");
    serde_json::from_str(&line).unwrap()
}

fn write_json_line(writer: &mut impl Write, message: &str) {
    writer.write_all(message.as_bytes()).unwrap();
    writer.write_all(b"\n").unwrap();
}
