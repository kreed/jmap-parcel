use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const MAX_PROCESSED_EMAILS: usize = 5000;
const MAX_SEEN_TRACKING: usize = 2000;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    /// RFC 3339 UTC timestamp of the newest email processed so far.
    #[serde(default)]
    pub last_received_at: Option<String>,
    /// Recently processed JMAP email IDs (bounded).
    #[serde(default)]
    pub processed_email_ids: Vec<String>,
    /// Tracking numbers already submitted to or observed in Parcel (normalized uppercase).
    #[serde(default)]
    pub seen_tracking_numbers: Vec<String>,
}

impl State {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read state file {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse state file {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create state dir {}", parent.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self)?;
        let mut file = fs::File::create(&tmp)
            .with_context(|| format!("failed to create temp state file {}", tmp.display()))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, path).with_context(|| {
            format!("failed to atomically replace state file {}", path.display())
        })?;
        Ok(())
    }

    pub fn is_email_processed(&self, id: &str) -> bool {
        self.processed_email_ids.iter().any(|x| x == id)
    }

    pub fn mark_email_processed(&mut self, id: String, received_at: &str) {
        if !self.is_email_processed(&id) {
            self.processed_email_ids.push(id);
            if self.processed_email_ids.len() > MAX_PROCESSED_EMAILS {
                let excess = self.processed_email_ids.len() - MAX_PROCESSED_EMAILS;
                self.processed_email_ids.drain(0..excess);
            }
        }
        let should_advance = match &self.last_received_at {
            Some(prev) => received_at > prev.as_str(),
            None => true,
        };
        if should_advance {
            self.last_received_at = Some(received_at.to_string());
        }
    }

    pub fn is_tracking_seen(&self, tracking: &str) -> bool {
        let norm = tracking.trim().to_ascii_uppercase();
        self.seen_tracking_numbers.iter().any(|x| x == &norm)
    }

    pub fn mark_tracking_seen(&mut self, tracking: &str) {
        let norm = tracking.trim().to_ascii_uppercase();
        if !self.seen_tracking_numbers.iter().any(|x| x == &norm) {
            self.seen_tracking_numbers.push(norm);
            if self.seen_tracking_numbers.len() > MAX_SEEN_TRACKING {
                let excess = self.seen_tracking_numbers.len() - MAX_SEEN_TRACKING;
                self.seen_tracking_numbers.drain(0..excess);
            }
        }
    }

    pub fn seen_tracking_set(&self) -> BTreeSet<String> {
        self.seen_tracking_numbers.iter().cloned().collect()
    }
}
