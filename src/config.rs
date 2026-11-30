use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "jmap-parcel",
    about = "Deterministically extract package tracking numbers from JMAP mail and add them to Parcel"
)]
pub struct Config {
    /// Base URL of the JMAP server (e.g. http://stalwart:18081 or https://mail.example.com)
    #[arg(long, env = "JMAP_URL")]
    pub jmap_url: String,

    /// JMAP username (email address or account login)
    #[arg(long, env = "JMAP_USERNAME")]
    pub jmap_username: String,

    /// JMAP password
    #[arg(long, env = "JMAP_PASSWORD")]
    pub jmap_password: String,

    /// Parcel API key from https://web.parcelapp.net (optional when --dry-run is set)
    #[arg(long, env = "PARCEL_API_KEY")]
    pub parcel_api_key: Option<String>,

    /// Path to persistent JSON state file
    #[arg(long, env = "STATE_PATH", default_value = "/data/state.json")]
    pub state_path: PathBuf,

    /// How many hours back to scan on initial run (or when no prior timestamp exists)
    #[arg(long, env = "LOOKBACK_HOURS", default_value_t = 48)]
    pub lookback_hours: u64,

    /// Optional comma-separated mailbox roles or names to restrict scanning to (e.g. "inbox").
    /// When omitted, scans all mailboxes except sent, drafts, trash, and junk.
    #[arg(long, env = "MAILBOXES", value_delimiter = ',')]
    pub mailboxes: Vec<String>,

    /// Maximum number of emails to fetch per run
    #[arg(long, env = "MAX_EMAILS", default_value_t = 100)]
    pub max_emails: usize,

    /// Maximum number of deliveries to submit to Parcel per run (Parcel enforces 20/day)
    #[arg(long, env = "MAX_ADDS_PER_RUN", default_value_t = 10)]
    pub max_adds_per_run: usize,

    /// Ask Parcel to send a push confirmation when adding a delivery
    #[arg(long, env = "SEND_PUSH_CONFIRMATION", default_value_t = true)]
    pub send_push_confirmation: bool,

    /// Log extracted packages without posting to Parcel or mutating state
    #[arg(long, env = "DRY_RUN", default_value_t = false)]
    pub dry_run: bool,
}
