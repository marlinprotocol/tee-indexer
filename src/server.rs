use alloy::primitives::{Address, U256};
use anyhow::Result;
use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use clap::Parser;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use tokio::net::TcpListener;
use tracing::error;
use tracing_subscriber::EnvFilter;

use crate::schema::balances;

mod schema;

async fn get_balance(
    State(state): State<String>,
    Path((token_str, holder_str)): Path<(String, String)>,
) -> Result<String, (StatusCode, String)> {
    let mut conn = SqliteConnection::establish(&state)
        .unwrap_or_else(|_| panic!("Error connecting to {}", state));

    let token = token_str
        .parse::<Address>()
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid token: {e}")))?;
    let holder = holder_str
        .parse::<Address>()
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid holder: {e}")))?;

    let balance = U256::from_le_bytes::<32>(
        balances::table
            .select(balances::balance)
            .filter(balances::token_address.eq(token.as_slice()))
            .filter(balances::holder_address.eq(holder.as_slice()))
            .first::<Vec<u8>>(&mut conn)
            .unwrap_or(vec![0; 32])
            .as_slice()
            .try_into()
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("invalid balance: {e}"),
                )
            })?,
    );

    Ok(balance.to_string())
}

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Args {
    /// Sqlite db file
    #[arg(long)]
    db_path: String,

    /// Listen address
    #[arg(long, default_value = "127.0.0.1:8000")]
    listen_address: String,
}

async fn run() -> anyhow::Result<()> {
    let args = Args::parse();

    let app = Router::new()
        .route("/v1/balance/{token}/{holder}", get(get_balance))
        .with_state(args.db_path);
    let listener = TcpListener::bind(args.listen_address).await?;

    axum::serve(listener, app).await.map_err(|e| e.into())
}

#[tokio::main]
async fn main() -> Result<()> {
    // seems messy, see if there is a better way
    let mut filter = EnvFilter::new("info");
    if let Ok(var) = std::env::var("RUST_LOG") {
        filter = filter.add_directive(var.parse()?);
    }
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_env_filter(filter)
        .init();

    let _ = run().await.inspect_err(|e| error!(?e, "run error"));

    Ok(())
}
