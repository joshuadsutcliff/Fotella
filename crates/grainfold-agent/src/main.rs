use std::{env, error::Error, process::ExitCode};

use grainfold_agent::AgentServer;
use grainfold_catalog::CatalogIndex;
use rmcp::{transport::stdio, ServiceExt};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("grainfold-agent: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut arguments = env::args_os();
    let program = arguments.next().unwrap_or_else(|| "grainfold-agent".into());
    let catalog_path = arguments.next().ok_or_else(|| usage(&program))?;
    let proposals_path = arguments.next().ok_or_else(|| usage(&program))?;
    if arguments.next().is_some() {
        return Err(usage(&program).into());
    }

    let catalog = CatalogIndex::open(catalog_path)?;
    let server = AgentServer::with_durable_queue(catalog, proposals_path)?
        .serve(stdio())
        .await?;
    server.waiting().await?;
    Ok(())
}

fn usage(program: &std::ffi::OsStr) -> String {
    format!(
        "usage: {} <catalog.sqlite3> <proposals.json>",
        program.to_string_lossy()
    )
}
