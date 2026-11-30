use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::{Value, json};

const JMAP_CORE: &str = "urn:ietf:params:jmap:core";
const JMAP_MAIL: &str = "urn:ietf:params:jmap:mail";
const EXCLUDED_ROLES: &[&str] = &["sent", "drafts", "trash", "junk"];

pub struct JmapClient {
    client: Client,
    api_url: String,
    username: String,
    password: String,
    account_id: String,
}

#[derive(Debug, Clone)]
pub struct EmailSummary {
    pub id: String,
    pub received_at: String,
    pub from_name: Option<String>,
    pub from_email: Option<String>,
    pub subject: String,
    pub text_body: String,
    pub html_body: String,
}

#[derive(Debug, Deserialize)]
struct Session {
    #[serde(rename = "primaryAccounts")]
    primary_accounts: HashMap<String, String>,
    #[serde(rename = "apiUrl")]
    api_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Mailbox {
    id: String,
    name: String,
    role: Option<String>,
}

impl JmapClient {
    pub fn connect(base_url: &str, username: &str, password: &str) -> Result<Self> {
        let base = base_url.trim_end_matches('/');
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .context("failed to build HTTP client")?;

        let session_url = format!("{base}/.well-known/jmap");
        let resp = client
            .get(&session_url)
            .basic_auth(username, Some(password))
            .send()
            .with_context(|| format!("failed to fetch JMAP session from {session_url}"))?;

        if !resp.status().is_success() {
            bail!("JMAP session request failed with HTTP {}", resp.status());
        }

        let session: Session = resp.json().context("failed to decode JMAP session JSON")?;
        let account_id = session
            .primary_accounts
            .get(JMAP_MAIL)
            .cloned()
            .context("JMAP session missing primary mail account")?;

        // Keep the configured base URL (important when Stalwart's public URL differs from
        // the cluster-internal JMAP URL), while honoring the path from apiUrl if present.
        let api_path = session
            .api_url
            .as_deref()
            .and_then(|u| reqwest::Url::parse(u).ok())
            .map(|u| u.path().to_string())
            .filter(|p| !p.is_empty() && p != "/")
            .unwrap_or_else(|| "/jmap/".to_string());
        let api_url = format!("{base}{api_path}");

        Ok(Self {
            client,
            api_url,
            username: username.to_string(),
            password: password.to_string(),
            account_id,
        })
    }

    fn call(&self, method: &str, args: Value) -> Result<Value> {
        let mut obj = args.as_object().cloned().unwrap_or_default();
        obj.insert(
            "accountId".to_string(),
            Value::String(self.account_id.clone()),
        );

        let body = json!({
            "using": [JMAP_CORE, JMAP_MAIL],
            "methodCalls": [[method, Value::Object(obj), "c0"]]
        });

        let resp = self
            .client
            .post(&self.api_url)
            .basic_auth(&self.username, Some(&self.password))
            .json(&body)
            .send()
            .with_context(|| format!("JMAP {method} request failed"))?;

        if !resp.status().is_success() {
            bail!("JMAP {method} returned HTTP {}", resp.status());
        }

        let payload: Value = resp.json().context("failed to decode JMAP response")?;
        let first = payload["methodResponses"]
            .get(0)
            .context("empty JMAP methodResponses")?;
        let resp_name = first.get(0).and_then(Value::as_str).unwrap_or("");
        let resp_body = first.get(1).cloned().unwrap_or(Value::Null);
        if resp_name != method {
            let err_type = resp_body
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            bail!("JMAP {method} returned error {resp_name}: {err_type}");
        }
        Ok(resp_body)
    }

    pub fn fetch_recent_emails(
        &self,
        after_rfc3339: &str,
        mailbox_filters: &[String],
        limit: usize,
    ) -> Result<Vec<EmailSummary>> {
        let mb_resp = self.call(
            "Mailbox/get",
            json!({ "properties": ["id", "name", "role"] }),
        )?;
        let mailboxes: Vec<Mailbox> = serde_json::from_value(mb_resp["list"].clone())
            .context("failed to decode Mailbox/get list")?;

        let filter = build_email_filter(after_rfc3339, &mailboxes, mailbox_filters);

        let query_resp = self.call(
            "Email/query",
            json!({
                "filter": filter,
                "sort": [{ "property": "receivedAt", "isAscending": true }],
                "limit": limit
            }),
        )?;

        let ids: Vec<String> = serde_json::from_value(query_resp["ids"].clone())
            .context("failed to decode Email/query ids")?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let get_resp = self.call(
            "Email/get",
            json!({
                "ids": ids,
                "properties": ["id", "receivedAt", "from", "subject", "textBody", "htmlBody", "bodyValues"],
                "fetchTextBodyValues": true,
                "fetchHTMLBodyValues": true,
                "maxBodyValueBytes": 262_144
            }),
        )?;

        let list = get_resp["list"]
            .as_array()
            .context("Email/get response missing list")?;

        let mut out = Vec::with_capacity(list.len());
        for item in list {
            let id = item["id"].as_str().unwrap_or_default().to_string();
            let received_at = item["receivedAt"].as_str().unwrap_or_default().to_string();
            let subject = item["subject"].as_str().unwrap_or_default().to_string();

            let first_from = item["from"].as_array().and_then(|a| a.first());
            let from_name = first_from
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let from_email = first_from
                .and_then(|f| f.get("email"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);

            let body_values = item.get("bodyValues").and_then(Value::as_object);
            let text_body = collect_body_parts(item.get("textBody"), body_values);
            let html_body = collect_body_parts(item.get("htmlBody"), body_values);

            out.push(EmailSummary {
                id,
                received_at,
                from_name,
                from_email,
                subject,
                text_body,
                html_body,
            });
        }

        Ok(out)
    }
}

fn build_email_filter(
    after_rfc3339: &str,
    mailboxes: &[Mailbox],
    mailbox_filters: &[String],
) -> Value {
    let mut conditions = vec![json!({ "after": after_rfc3339 })];

    if !mailbox_filters.is_empty() {
        let wanted: Vec<String> = mailbox_filters
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let matched_ids: Vec<Value> = mailboxes
            .iter()
            .filter(|mb| {
                let role_match = mb
                    .role
                    .as_deref()
                    .is_some_and(|r| wanted.contains(&r.to_ascii_lowercase()));
                let name_match = wanted.contains(&mb.name.to_ascii_lowercase());
                role_match || name_match
            })
            .map(|mb| json!({ "inMailbox": mb.id }))
            .collect();
        if matched_ids.len() == 1 {
            conditions.push(matched_ids.into_iter().next().unwrap());
        } else if !matched_ids.is_empty() {
            conditions.push(json!({ "operator": "OR", "conditions": matched_ids }));
        }
    } else {
        for mb in mailboxes {
            if mb
                .role
                .as_deref()
                .is_some_and(|r| EXCLUDED_ROLES.contains(&r.to_ascii_lowercase().as_str()))
            {
                conditions.push(json!({ "inMailboxOtherThan": [mb.id] }));
            }
        }
    }

    if conditions.len() == 1 {
        conditions.into_iter().next().unwrap()
    } else {
        json!({ "operator": "AND", "conditions": conditions })
    }
}

fn collect_body_parts(
    parts: Option<&Value>,
    body_values: Option<&serde_json::Map<String, Value>>,
) -> String {
    let (Some(parts), Some(values)) = (parts.and_then(Value::as_array), body_values) else {
        return String::new();
    };
    let mut combined = String::new();
    for part in parts {
        if let Some(part_id) = part.get("partId").and_then(Value::as_str)
            && let Some(val) = values
                .get(part_id)
                .and_then(|v| v.get("value"))
                .and_then(Value::as_str)
        {
            if !combined.is_empty() {
                combined.push('\n');
            }
            combined.push_str(val);
        }
    }
    combined
}
