mod config;
mod extract;
mod jmap;
mod parcel;
mod state;

use anyhow::{Context, Result, bail};
use clap::Parser;
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use crate::config::Config;
use crate::extract::extract_packages;
use crate::jmap::JmapClient;
use crate::parcel::ParcelClient;
use crate::state::State;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cfg = Config::parse();
    run(&cfg)
}

fn run(cfg: &Config) -> Result<()> {
    let mut state = State::load(&cfg.state_path)?;

    let after = match &state.last_received_at {
        Some(ts) => {
            // Re-scan a 5-minute overlap window to avoid missing messages that arrived
            // concurrently with the previous run; processed_email_ids deduplicates them.
            OffsetDateTime::parse(ts, &Rfc3339)
                .map(|dt| {
                    (dt - Duration::minutes(5))
                        .format(&Rfc3339)
                        .unwrap_or_else(|_| ts.clone())
                })
                .unwrap_or_else(|_| ts.clone())
        }
        None => {
            let start = OffsetDateTime::now_utc() - Duration::hours(cfg.lookback_hours as i64);
            start
                .format(&Rfc3339)
                .context("failed to format lookback timestamp")?
        }
    };

    info!(jmap_url = %cfg.jmap_url, after = %after, dry_run = cfg.dry_run, "connecting to JMAP");
    let jmap = JmapClient::connect(&cfg.jmap_url, &cfg.jmap_username, &cfg.jmap_password)?;
    let emails = jmap.fetch_recent_emails(&after, &cfg.mailboxes, cfg.max_emails)?;
    info!(count = emails.len(), "fetched candidate emails");

    let parcel = if cfg.dry_run {
        None
    } else {
        let Some(api_key) = cfg.parcel_api_key.as_deref().filter(|s| !s.is_empty()) else {
            bail!("PARCEL_API_KEY is required unless --dry-run is set");
        };
        Some(ParcelClient::new(api_key.to_string())?)
    };

    let mut known_tracking = state.seen_tracking_set();
    if let Some(client) = &parcel {
        match client.recent_tracking_numbers() {
            Ok(remote) => {
                info!(count = remote.len(), "loaded recent deliveries from Parcel");
                for tn in remote {
                    state.mark_tracking_seen(&tn);
                    known_tracking.insert(tn);
                }
            }
            Err(err) => {
                warn!(error = %err, "could not fetch existing Parcel deliveries; relying on local state");
            }
        }
    }

    let mut added = 0usize;
    let mut skipped_limit = false;

    for email in &emails {
        if state.is_email_processed(&email.id) {
            continue;
        }

        let packages = extract_packages(email);
        let mut email_fully_handled = true;

        for pkg in packages {
            if known_tracking.contains(&pkg.tracking_number)
                || state.is_tracking_seen(&pkg.tracking_number)
            {
                info!(
                    tracking = %pkg.tracking_number,
                    carrier = %pkg.carrier_code,
                    "skipping already tracked package"
                );
                continue;
            }

            if added >= cfg.max_adds_per_run {
                warn!(
                    max_adds_per_run = cfg.max_adds_per_run,
                    "reached per-run Parcel add limit; remaining emails will retry next run"
                );
                email_fully_handled = false;
                skipped_limit = true;
                break;
            }

            if cfg.dry_run {
                info!(
                    tracking = %pkg.tracking_number,
                    carrier = %pkg.carrier_code,
                    description = %pkg.description,
                    "[dry-run] would add delivery to Parcel"
                );
                known_tracking.insert(pkg.tracking_number);
                added += 1;
            } else if let Some(client) = &parcel {
                match client.add_delivery(
                    &pkg.tracking_number,
                    &pkg.carrier_code,
                    &pkg.description,
                    cfg.send_push_confirmation,
                ) {
                    Ok(()) => {
                        info!(
                            tracking = %pkg.tracking_number,
                            carrier = %pkg.carrier_code,
                            description = %pkg.description,
                            "added delivery to Parcel"
                        );
                        state.mark_tracking_seen(&pkg.tracking_number);
                        known_tracking.insert(pkg.tracking_number);
                        added += 1;
                    }
                    Err(err) => {
                        warn!(
                            tracking = %pkg.tracking_number,
                            carrier = %pkg.carrier_code,
                            error = %err,
                            "failed to add delivery to Parcel"
                        );
                        email_fully_handled = false;
                    }
                }
            }
        }

        if email_fully_handled && !cfg.dry_run {
            state.mark_email_processed(email.id.clone(), &email.received_at);
        }
        if skipped_limit {
            break;
        }
    }

    if !cfg.dry_run {
        state.save(&cfg.state_path)?;
    }

    info!(added, dry_run = cfg.dry_run, "sync complete");
    Ok(())
}
