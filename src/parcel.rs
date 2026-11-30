use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};

const PARCEL_BASE_URL: &str = "https://api.parcel.app/external";

pub struct ParcelClient {
    client: Client,
    api_key: String,
}

#[derive(Debug, Deserialize)]
struct DeliveriesResponse {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    deliveries: Vec<ExistingDelivery>,
    #[serde(default)]
    error_message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ExistingDelivery {
    #[serde(default)]
    tracking_number: String,
}

#[derive(Debug, Serialize)]
struct AddDeliveryRequest<'a> {
    tracking_number: &'a str,
    carrier_code: &'a str,
    description: &'a str,
    send_push_confirmation: bool,
}

#[derive(Debug, Deserialize)]
struct AddDeliveryResponse {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    error_message: Option<String>,
}

impl ParcelClient {
    pub fn new(api_key: String) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .context("failed to build Parcel HTTP client")?;
        Ok(Self { client, api_key })
    }

    /// Fetch recent deliveries from Parcel so we avoid wasting POST quota on duplicates.
    pub fn recent_tracking_numbers(&self) -> Result<BTreeSet<String>> {
        let url = format!("{PARCEL_BASE_URL}/deliveries/?filter_mode=recent");
        let resp = self
            .client
            .get(&url)
            .header("api-key", &self.api_key)
            .send()
            .context("Parcel GET deliveries request failed")?;

        if !resp.status().is_success() {
            bail!("Parcel GET deliveries returned HTTP {}", resp.status());
        }

        let body: DeliveriesResponse = resp
            .json()
            .context("failed to decode Parcel deliveries response")?;
        if !body.success {
            bail!(
                "Parcel GET deliveries failed: {}",
                body.error_message.unwrap_or_else(|| "unknown error".into())
            );
        }

        Ok(body
            .deliveries
            .into_iter()
            .map(|d| d.tracking_number.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect())
    }

    pub fn add_delivery(
        &self,
        tracking_number: &str,
        carrier_code: &str,
        description: &str,
        send_push_confirmation: bool,
    ) -> Result<()> {
        let url = format!("{PARCEL_BASE_URL}/add-delivery/");
        let payload = AddDeliveryRequest {
            tracking_number,
            carrier_code,
            description,
            send_push_confirmation,
        };

        let resp = self
            .client
            .post(&url)
            .header("api-key", &self.api_key)
            .json(&payload)
            .send()
            .context("Parcel POST add-delivery request failed")?;

        if !resp.status().is_success() {
            bail!("Parcel POST add-delivery returned HTTP {}", resp.status());
        }

        let body: AddDeliveryResponse = resp
            .json()
            .context("failed to decode Parcel add-delivery response")?;
        if !body.success {
            bail!(
                "Parcel add-delivery rejected {} ({}): {}",
                tracking_number,
                carrier_code,
                body.error_message.unwrap_or_else(|| "unknown error".into())
            );
        }

        Ok(())
    }
}
