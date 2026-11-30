use std::collections::BTreeMap;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::jmap::EmailSummary;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedPackage {
    pub tracking_number: String,
    pub carrier_code: String,
    pub description: String,
}

pub fn extract_packages(email: &EmailSummary) -> Vec<ExtractedPackage> {
    let mut found: BTreeMap<String, ExtractedPackage> = BTreeMap::new();
    let default_desc = build_default_description(email);

    // 1. Schema.org JSON-LD (highest precision)
    for pkg in extract_from_json_ld(&email.html_body, &default_desc) {
        found.entry(pkg.tracking_number.clone()).or_insert(pkg);
    }

    // 2. Carrier tracking URLs in HTML and plain text
    for body in [&email.html_body, &email.text_body] {
        for (carrier, tracking) in extract_from_urls(body) {
            let norm = normalize_tracking(&tracking);
            found
                .entry(norm.clone())
                .or_insert_with(|| ExtractedPackage {
                    tracking_number: norm,
                    carrier_code: carrier,
                    description: default_desc.clone(),
                });
        }
    }

    // 3. Check-digit-validated tracking numbers in plain text + stripped HTML
    let stripped_html = strip_html(&email.html_body);
    let combined = format!("{}\n{}\n{}", email.subject, email.text_body, stripped_html);
    let has_shipping_ctx = has_shipping_context(&combined);
    let has_fedex_ctx = combined.to_ascii_lowercase().contains("fedex");
    let has_ontrac_ctx = combined.to_ascii_lowercase().contains("ontrac");

    for (carrier, tracking) in
        extract_from_text(&combined, has_shipping_ctx, has_fedex_ctx, has_ontrac_ctx)
    {
        let norm = normalize_tracking(&tracking);
        found
            .entry(norm.clone())
            .or_insert_with(|| ExtractedPackage {
                tracking_number: norm,
                carrier_code: carrier,
                description: default_desc.clone(),
            });
    }

    found.into_values().collect()
}

fn normalize_tracking(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_uppercase()
}

fn map_carrier_name(name: &str) -> Option<&'static str> {
    let lower = name.trim().to_ascii_lowercase();
    if lower.contains("ups") || lower.contains("united parcel") {
        Some("ups")
    } else if lower.contains("usps") || lower.contains("postal service") {
        Some("usps")
    } else if lower.contains("fedex") || lower.contains("federal express") {
        Some("fedex")
    } else if lower.contains("dhl") {
        Some("dhl")
    } else if lower.contains("ontrac") {
        Some("ontrac")
    } else if lower.contains("lasership") {
        Some("lasership")
    } else {
        None
    }
}

fn infer_carrier_from_number(tracking: &str) -> Option<&'static str> {
    let norm = normalize_tracking(tracking);
    if is_valid_ups(&norm) {
        Some("ups")
    } else if is_valid_usps_impb(&norm) || is_valid_s10(&norm) {
        Some("usps")
    } else if is_valid_fedex_12(&norm) || is_valid_fedex_15(&norm) {
        Some("fedex")
    } else {
        None
    }
}

fn extract_from_json_ld(html: &str, default_desc: &str) -> Vec<ExtractedPackage> {
    static SCRIPT_RE: OnceLock<Regex> = OnceLock::new();
    let re = SCRIPT_RE.get_or_init(|| {
        Regex::new(
            r#"(?is)<script[^>]*type\s*=\s*["']application/ld\+json["'][^>]*>(.*?)</script>"#,
        )
        .unwrap()
    });

    let mut out = Vec::new();
    for cap in re.captures_iter(html) {
        let Some(raw) = cap.get(1).map(|m| m.as_str().trim()) else {
            continue;
        };
        if let Ok(val) = serde_json::from_str::<Value>(raw) {
            collect_json_ld_value(&val, default_desc, &mut out);
        }
    }
    out
}

fn collect_json_ld_value(val: &Value, default_desc: &str, out: &mut Vec<ExtractedPackage>) {
    match val {
        Value::Array(items) => {
            for item in items {
                collect_json_ld_value(item, default_desc, out);
            }
        }
        Value::Object(map) => {
            if let Some(graph) = map.get("@graph") {
                collect_json_ld_value(graph, default_desc, out);
            }
            if let Some(tracking_raw) = map.get("trackingNumber").and_then(Value::as_str) {
                let tracking = normalize_tracking(tracking_raw);
                if tracking.len() >= 8 {
                    let carrier_name = map
                        .get("carrier")
                        .and_then(|c| c.get("name").and_then(Value::as_str).or_else(|| c.as_str()));
                    let carrier = carrier_name
                        .and_then(map_carrier_name)
                        .or_else(|| infer_carrier_from_number(&tracking));
                    if let Some(carrier_code) = carrier {
                        let merchant = map
                            .get("partOfOrder")
                            .and_then(|o| o.get("merchant"))
                            .and_then(|m| m.get("name"))
                            .and_then(Value::as_str)
                            .or_else(|| {
                                map.get("merchant")
                                    .and_then(|m| m.get("name"))
                                    .and_then(Value::as_str)
                            });
                        let item = map
                            .get("itemShipped")
                            .and_then(|i| i.get("name"))
                            .and_then(Value::as_str);
                        let desc = match (merchant, item) {
                            (Some(m), Some(i)) => truncate_desc(&format!("{m} — {i}")),
                            (Some(m), None) => truncate_desc(m),
                            _ => default_desc.to_string(),
                        };
                        out.push(ExtractedPackage {
                            tracking_number: tracking,
                            carrier_code: carrier_code.to_string(),
                            description: desc,
                        });
                    }
                }
            }
            // Recurse into nested objects (e.g. orderedItem)
            for child in map.values() {
                if child.is_object() || child.is_array() {
                    collect_json_ld_value(child, default_desc, out);
                }
            }
        }
        _ => {}
    }
}

fn extract_from_urls(text: &str) -> Vec<(String, String)> {
    static URL_RULES: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    let rules = URL_RULES.get_or_init(|| {
        vec![
            (
                "ups",
                Regex::new(r#"(?i)ups\.com/[^\s"'<>]*?(?:tracknum|trackNums|TrackingNumber)=([A-Z0-9]{12,24})"#)
                    .unwrap(),
            ),
            (
                "fedex",
                Regex::new(r#"(?i)fedex\.com/[^\s"'<>]*?(?:trknbr|tracknumbers)=([0-9]{12,22})"#)
                    .unwrap(),
            ),
            (
                "usps",
                Regex::new(r#"(?i)usps\.com/[^\s"'<>]*?(?:tLabels|qtc_tLabels1)=([A-Z0-9]{13,34})"#)
                    .unwrap(),
            ),
            (
                "dhl",
                Regex::new(r#"(?i)dhl\.com/[^\s"'<>]*?(?:tracking-id|AWB)=([A-Z0-9]{10,22})"#)
                    .unwrap(),
            ),
            (
                "ontrac",
                Regex::new(r#"(?i)ontrac\.com/[^\s"'<>]*?(?:tracking_number|number)=([A-Z0-9]{12,20})"#)
                    .unwrap(),
            ),
            (
                "lasership",
                Regex::new(r#"(?i)lasership\.com/track/([A-Z0-9]{10,20})"#).unwrap(),
            ),
        ]
    });

    let mut out = Vec::new();
    for (carrier, re) in rules {
        for cap in re.captures_iter(text) {
            if let Some(m) = cap.get(1) {
                let mut tracking = normalize_tracking(m.as_str());
                if *carrier == "usps" {
                    tracking = strip_usps_routing_prefix(&tracking);
                }
                if *carrier == "ups" && !is_valid_ups(&tracking) {
                    continue;
                }
                out.push(((*carrier).to_string(), tracking));
            }
        }
    }
    out
}

fn extract_from_text(
    text: &str,
    has_shipping_ctx: bool,
    has_fedex_ctx: bool,
    has_ontrac_ctx: bool,
) -> Vec<(String, String)> {
    static UPS_RE: OnceLock<Regex> = OnceLock::new();
    static USPS_IMPB_RE: OnceLock<Regex> = OnceLock::new();
    static USPS_S10_RE: OnceLock<Regex> = OnceLock::new();
    static FEDEX_15_RE: OnceLock<Regex> = OnceLock::new();
    static FEDEX_12_RE: OnceLock<Regex> = OnceLock::new();
    static ONTRAC_RE: OnceLock<Regex> = OnceLock::new();

    let mut out = Vec::new();

    // UPS 1Z (strong format + check digit, safe even without extra context)
    let ups_re = UPS_RE.get_or_init(|| Regex::new(r"(?i)\b1Z(?:[\s-]?[A-Z0-9]){16}\b").unwrap());
    for m in ups_re.find_iter(text) {
        let norm = normalize_tracking(m.as_str());
        if is_valid_ups(&norm) {
            out.push(("ups".to_string(), norm));
        }
    }

    // USPS S10 international (e.g. EA123456789US)
    let s10_re = USPS_S10_RE.get_or_init(|| Regex::new(r"\b[A-Z]{2}\d{9}US\b").unwrap());
    for m in s10_re.find_iter(text) {
        let norm = normalize_tracking(m.as_str());
        if is_valid_s10(&norm) {
            out.push(("usps".to_string(), norm));
        }
    }

    // USPS IMpb (20-22 digits starting with 92/93/94/95, optionally prefixed with 420 + 5-digit ZIP)
    let usps_re =
        USPS_IMPB_RE.get_or_init(|| Regex::new(r"\b(?:420\d{5})?(?:9[2345]\d{18,20})\b").unwrap());
    for m in usps_re.find_iter(text) {
        let norm = strip_usps_routing_prefix(m.as_str());
        if is_valid_usps_impb(&norm) {
            out.push(("usps".to_string(), norm));
        }
    }

    // FedEx 15-digit & 12-digit (require FedEx + shipping context to prevent invoice false positives)
    if has_fedex_ctx && has_shipping_ctx {
        let f15_re = FEDEX_15_RE.get_or_init(|| Regex::new(r"\b\d{15}\b").unwrap());
        for m in f15_re.find_iter(text) {
            if is_valid_fedex_15(m.as_str()) {
                out.push(("fedex".to_string(), m.as_str().to_string()));
            }
        }
        let f12_re = FEDEX_12_RE.get_or_init(|| Regex::new(r"\b\d{12}\b").unwrap());
        for m in f12_re.find_iter(text) {
            if is_valid_fedex_12(m.as_str()) {
                out.push(("fedex".to_string(), m.as_str().to_string()));
            }
        }
    }

    // OnTrac (C or D + 14 digits, requires OnTrac context)
    if has_ontrac_ctx && has_shipping_ctx {
        let ontrac_re = ONTRAC_RE.get_or_init(|| Regex::new(r"\b[CD]\d{14}\b").unwrap());
        for m in ontrac_re.find_iter(text) {
            out.push(("ontrac".to_string(), m.as_str().to_string()));
        }
    }

    out
}

fn has_shipping_context(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "tracking",
        "shipment",
        "shipped",
        "delivery",
        "package",
        "parcel",
        "carrier",
        "out for delivery",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn strip_usps_routing_prefix(digits: &str) -> String {
    if digits.len() == 30 && digits.starts_with("420") {
        digits[8..].to_string()
    } else if digits.len() == 34 && digits.starts_with("420") {
        digits[12..].to_string()
    } else {
        digits.to_string()
    }
}

/// UPS 1Z mod-10 check digit validation.
pub fn is_valid_ups(tracking: &str) -> bool {
    let bytes = tracking.as_bytes();
    if bytes.len() != 18 || !tracking.starts_with("1Z") {
        return false;
    }
    let Some(expected) = (bytes[17] as char).to_digit(10) else {
        return false;
    };

    let mut sum = 0u32;
    for (idx, &b) in bytes[2..17].iter().enumerate() {
        let val = match b {
            b'0'..=b'9' => (b - b'0') as u32,
            b'A'..=b'Z' => ((b - b'A' + 2) % 10) as u32,
            _ => return false,
        };
        sum += if idx % 2 == 0 { val } else { val * 2 };
    }
    let check = (10 - (sum % 10)) % 10;
    check == expected
}

/// USPS IMpb mod-10 (weights 3, 1 from right to left) check digit validation.
pub fn is_valid_usps_impb(tracking: &str) -> bool {
    let bytes = tracking.as_bytes();
    if !(20..=22).contains(&bytes.len()) || !bytes.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let expected = (bytes[bytes.len() - 1] - b'0') as u32;
    let mut sum = 0u32;
    for (i, &b) in bytes[..bytes.len() - 1].iter().rev().enumerate() {
        let d = (b - b'0') as u32;
        sum += if i % 2 == 0 { d * 3 } else { d };
    }
    let check = (10 - (sum % 10)) % 10;
    check == expected
}

/// UPU S10 international postal check digit validation (e.g. EA123456789US).
pub fn is_valid_s10(tracking: &str) -> bool {
    let bytes = tracking.as_bytes();
    if bytes.len() != 13
        || !bytes[0].is_ascii_uppercase()
        || !bytes[1].is_ascii_uppercase()
        || !bytes[11].is_ascii_uppercase()
        || !bytes[12].is_ascii_uppercase()
        || !bytes[2..11].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    const WEIGHTS: [u32; 8] = [8, 6, 4, 2, 3, 5, 9, 7];
    let sum: u32 = bytes[2..10]
        .iter()
        .zip(WEIGHTS)
        .map(|(&b, w)| (b - b'0') as u32 * w)
        .sum();
    let check = match 11 - (sum % 11) {
        10 => 0,
        11 => 5,
        n => n,
    };
    check == (bytes[10] - b'0') as u32
}

/// FedEx 12-digit Express check digit (weights 3, 1, 7 mod 11).
pub fn is_valid_fedex_12(tracking: &str) -> bool {
    let bytes = tracking.as_bytes();
    if bytes.len() != 12 || !bytes.iter().all(u8::is_ascii_digit) {
        return false;
    }
    const WEIGHTS: [u32; 3] = [3, 1, 7];
    let sum: u32 = bytes[..11]
        .iter()
        .enumerate()
        .map(|(i, &b)| (b - b'0') as u32 * WEIGHTS[i % 3])
        .sum();
    let rem = sum % 11;
    let check = if rem == 10 { 0 } else { rem };
    check == (bytes[11] - b'0') as u32
}

/// FedEx 15-digit Ground check digit (weights 3, 1 from right to left mod 10).
pub fn is_valid_fedex_15(tracking: &str) -> bool {
    let bytes = tracking.as_bytes();
    if bytes.len() != 15 || !bytes.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let mut sum = 0u32;
    for (i, &b) in bytes[..14].iter().rev().enumerate() {
        let d = (b - b'0') as u32;
        sum += if i % 2 == 0 { d * 3 } else { d };
    }
    let check = (10 - (sum % 10)) % 10;
    check == (bytes[14] - b'0') as u32
}

fn strip_html(html: &str) -> String {
    static STYLE_SCRIPT_RE: OnceLock<Regex> = OnceLock::new();
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    let ss_re = STYLE_SCRIPT_RE
        .get_or_init(|| Regex::new(r"(?is)<(script|style)[^>]*>.*?</(script|style)>").unwrap());
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"(?s)<[^>]+>").unwrap());
    let no_scripts = ss_re.replace_all(html, " ");
    tag_re.replace_all(&no_scripts, " ").into_owned()
}

fn build_default_description(email: &EmailSummary) -> String {
    let sender = email
        .from_name
        .as_deref()
        .or_else(|| {
            email
                .from_email
                .as_deref()
                .and_then(|e| e.split('@').nth(1))
        })
        .unwrap_or("Package");

    let mut subj = email.subject.trim();
    for prefix in ["Re:", "RE:", "Fwd:", "FWD:", "Fw:"] {
        if let Some(rest) = subj.strip_prefix(prefix) {
            subj = rest.trim();
        }
    }

    let combined = if subj.is_empty() {
        sender.to_string()
    } else if subj
        .to_ascii_lowercase()
        .contains(&sender.to_ascii_lowercase())
    {
        subj.to_string()
    } else {
        format!("{sender} — {subj}")
    };
    truncate_desc(&combined)
}

fn truncate_desc(s: &str) -> String {
    let clean: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    const MAX: usize = 80;
    if clean.chars().count() <= MAX {
        clean
    } else {
        let mut out: String = clean.chars().take(MAX - 1).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_email(from_name: &str, subject: &str, text: &str, html: &str) -> EmailSummary {
        EmailSummary {
            id: "M1".into(),
            received_at: "2026-11-30T14:00:00Z".into(),
            from_name: Some(from_name.into()),
            from_email: Some("orders@example.com".into()),
            subject: subject.into(),
            text_body: text.into(),
            html_body: html.into(),
        }
    }

    #[test]
    fn ups_check_digit_validation() {
        assert!(is_valid_ups("1ZV215160291732401"));
        assert!(is_valid_ups("1ZV215160299737213"));
        assert!(!is_valid_ups("1ZV215160291732402"));
        assert!(!is_valid_ups("1ZSHORT"));
    }

    #[test]
    fn usps_s10_and_impb_validation() {
        assert!(is_valid_s10("EA123456785US"));
        assert!(!is_valid_s10("EA123456789US"));
        assert!(is_valid_usps_impb("9400111899223397654320"));
        assert!(!is_valid_usps_impb("9400111899223397654325"));
    }

    #[test]
    fn fedex_check_digits() {
        assert!(is_valid_fedex_12("784910293846"));
        assert!(!is_valid_fedex_12("784910293840"));
    }

    #[test]
    fn extracts_ups_from_plain_text() {
        let email = sample_email(
            "Acme Supply",
            "Your order has shipped",
            "Track your UPS package: 1ZV215160291732401",
            "",
        );
        let pkgs = extract_packages(&email);
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].tracking_number, "1ZV215160291732401");
        assert_eq!(pkgs[0].carrier_code, "ups");
        assert_eq!(pkgs[0].description, "Acme Supply — Your order has shipped");
    }

    #[test]
    fn extracts_from_json_ld() {
        let html = r#"
        <html><head><script type="application/ld+json">
        {
          "@context": "https://schema.org",
          "@type": "ParcelDelivery",
          "carrier": { "@type": "Organization", "name": "UPS" },
          "trackingNumber": "1ZV215160291732401",
          "itemShipped": { "@type": "Product", "name": "Mechanical Keyboard" },
          "partOfOrder": { "@type": "Order", "merchant": { "@type": "Organization", "name": "Keychron" } }
        }
        </script></head><body>Shipped!</body></html>
        "#;
        let email = sample_email("Keychron", "Order #42 shipped", "", html);
        let pkgs = extract_packages(&email);
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].tracking_number, "1ZV215160291732401");
        assert_eq!(pkgs[0].carrier_code, "ups");
        assert_eq!(pkgs[0].description, "Keychron — Mechanical Keyboard");
    }

    #[test]
    fn extracts_from_carrier_url() {
        let html = r#"<a href="https://tools.usps.com/go/TrackConfirmAction?tLabels=9400111899223397654320">Track</a>"#;
        let email = sample_email("Shop", "Shipped", "", html);
        let pkgs = extract_packages(&email);
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].carrier_code, "usps");
        assert_eq!(pkgs[0].tracking_number, "9400111899223397654320");
    }

    #[test]
    fn ignores_random_12_digit_numbers_without_fedex_context() {
        let email = sample_email(
            "Bank",
            "Monthly statement",
            "Reference number 784910293846 for your account.",
            "",
        );
        assert!(extract_packages(&email).is_empty());
    }
}
