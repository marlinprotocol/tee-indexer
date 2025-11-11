pub mod schema;

use std::time::Duration;

use alloy::primitives::{Address, U256};
use alloy::providers::Provider;
use alloy::providers::ProviderBuilder;
use alloy::rpc::types::eth::Filter;
use anyhow::{Context, Result, anyhow};
use clap::Parser;
use diesel::{Connection, ExpressionMethods, QueryDsl, RunQueryDsl, SqliteConnection};
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use tracing::{error, info, instrument};
use tracing_subscriber::EnvFilter;

use crate::schema::balances;

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Args {
    /// Sqlite db file
    #[arg(long)]
    db_path: String,

    /// RPC URL
    #[arg(short, long)]
    rpc: String,

    /// Market contract
    #[arg(short, long)]
    contract: String,

    /// Start block for log parsing
    #[arg(short, long)]
    start_block: i64,

    /// Size of block range for fetching logs
    #[arg(long, default_value = "2000")]
    range_size: i64,
}

pub const MIGRATIONS: EmbeddedMigrations = embed_migrations!("./migrations");

#[instrument(level = "info", skip_all, parent = None)]
async fn event_loop(
    conn: &mut SqliteConnection,
    rpc: &str,
    contract: &str,
    range_size: i64,
) -> Result<()> {
    // fetch last updated block from the db
    let mut last_updated = schema::sync::table
        .select(schema::sync::block)
        .limit(1)
        .load::<i64>(conn)
        .context("failed to fetch last updated block")?
        .into_iter()
        .last()
        .ok_or(anyhow!(
            "no last updated block found, should never happen unless the database is corrupted"
        ))?;

    info!(block = last_updated, "last updated");

    // create a provider
    let provider = ProviderBuilder::new().connect_http(rpc.parse().context("invalid rpc uri")?);

    loop {
        // fetch latest block from the rpc
        let latest_block = provider
            .get_block_number()
            .await
            .context("failed to query latest block number")? as i64;

        info!(block = latest_block, "latest block");

        // should not really ever be true
        // effectively means the rpc was rolled back
        if latest_block < last_updated {
            return Err(anyhow!(
                "rpc is behind the db, should never happen unless the rpc was rolled back"
            ));
        }

        if latest_block == last_updated {
            // we are up to date, simply sleep for a bit
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }

        // start from the next block to what has already been processed
        let start_block = last_updated + 1;
        // cap block range using range_size
        // might need some babysitting during initial sync
        let end_block = std::cmp::min(start_block + range_size - 1, latest_block);

        info!(start_block, end_block, "fetching range");

        let logs = provider
            .get_logs(
                &Filter::new()
                    .from_block(start_block as u64)
                    .to_block(end_block as u64)
                    .address(
                        contract
                            .parse::<Address>()
                            .context("failed to parse contract address")?,
                    )
                    .event("Transfer(address,address,uint256)"),
            )
            .await
            .context(format!(
                "failed to fetch logs from {} to {}",
                start_block, end_block
            ))?;

        info!(start_block, end_block, "processing range");

        // execute db writes within a transaction for consistency
        // NOTE: diesel transactions are synchronous, async is not allowed inside
        // might be limiting for certain things like making rpc queries while processing logs
        // using a temporary tokio runtime is a possibility
        conn.transaction(|conn| {
            for log in logs {
                info!(?log, "processing");

                let token = log.inner.address;
                let from: [u8; 20] = log.topics()[1].as_slice()[12..].try_into().unwrap();
                let to: [u8; 20] = log.topics()[2].as_slice()[12..].try_into().unwrap();
                let amount = U256::from_be_bytes::<32>(
                    log.inner
                        .data
                        .data
                        .as_ref()
                        .try_into()
                        .context("failed to parse amount")?,
                );

                if amount == 0 {
                    continue;
                }

                if from != [0; 20] {
                    // ideally you would do balance = balance - amount
                    // but sqlite does not allow 256-bit integers so we store as binary
                    // without arithmetic operations possible
                    // WARN: this read-then-write pattern only works because of no other writers
                    let old_amount: [u8; 32] = balances::table
                        .select(balances::balance)
                        .filter(balances::token_address.eq(token.as_slice()))
                        .filter(balances::holder_address.eq(from.as_slice()))
                        .first::<Vec<u8>>(conn)
                        .context("failed to get old balance")?
                        .as_slice()
                        .try_into()
                        .context("invalid amount size")?;

                    let new_amount = U256::from_le_bytes(old_amount)
                        .saturating_sub(amount)
                        .to_le_bytes::<32>();

                    // target sql:
                    // UPDATE balances
                    // SET balance = <new_amount>
                    // WHERE token_address = "<token_address>"
                    // AND holder_address = "<holder_address>";
                    let count = if new_amount == [0; 32] {
                        diesel::delete(balances::table)
                            .filter(balances::token_address.eq(token.as_slice()))
                            .filter(balances::holder_address.eq(from.as_slice()))
                            .execute(conn)
                            .context("failed to update job")?
                    } else {
                        diesel::update(balances::table)
                            .filter(balances::token_address.eq(token.as_slice()))
                            .filter(balances::holder_address.eq(from.as_slice()))
                            .set(balances::balance.eq(new_amount))
                            .execute(conn)
                            .context("failed to update job")?
                    };

                    if count != 1 {
                        // !!! should never happen
                        // we have failed to make any changes
                        // the only real condition is when the job does not exist or is closed
                        // we error out for now, can consider just moving on
                        return Err(anyhow::anyhow!("could not find job"));
                    }
                }

                if to != [0; 20] {
                    // ideally you would do balance = balance - amount
                    // but sqlite does not allow 256-bit integers so we store as binary
                    // without arithmetic operations possible
                    // WARN: this read-then-write pattern only works because of no other writers
                    let old_amount: [u8; 32] = balances::table
                        .select(balances::balance)
                        .filter(balances::token_address.eq(token.as_slice()))
                        .filter(balances::holder_address.eq(to.as_slice()))
                        .first::<Vec<u8>>(conn)
                        .unwrap_or(vec![0; 32])
                        .as_slice()
                        .try_into()
                        .context("invalid amount size")?;

                    let new_amount = U256::from_le_bytes(old_amount)
                        .saturating_add(amount)
                        .to_le_bytes::<32>();

                    // target sql:
                    // UPDATE balances
                    // SET balance = <new_amount>
                    // WHERE token_address = "<token_address>"
                    // AND holder_address = "<holder_address>";
                    let count = diesel::insert_into(balances::table)
                        .values((
                            balances::token_address.eq(token.as_slice()),
                            balances::holder_address.eq(to.as_slice()),
                            balances::balance.eq(new_amount),
                        ))
                        .on_conflict((balances::token_address, balances::holder_address))
                        .do_update()
                        .set(balances::balance.eq(new_amount))
                        .execute(conn)
                        .context("failed to update job")?;

                    if count != 1 {
                        // !!! should never happen
                        // we have failed to make any changes
                        // the only real condition is when the job does not exist or is closed
                        // we error out for now, can consider just moving on
                        return Err(anyhow::anyhow!("could not find job"));
                    }
                }
            }
            diesel::update(schema::sync::table)
                .set(schema::sync::block.eq(end_block as i64))
                .execute(conn)
                .context("failed to update latest block")
        })?;

        last_updated = end_block;
    }
}

async fn run() -> Result<()> {
    let args = Args::parse();

    let mut conn = SqliteConnection::establish(&args.db_path)
        .unwrap_or_else(|_| panic!("Error connecting to {}", args.db_path));

    // apply pending migrations
    info!("Applying pending migrations");
    conn.run_pending_migrations(MIGRATIONS)
        // error is not sized, pain to handle the usual way
        .expect("failed to apply migrations");
    info!("Applied pending migrations");

    event_loop(&mut conn, &args.rpc, &args.contract, args.range_size).await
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
