//! Deliberately narrow address lookup for House Settings.
//!
//! This is not a generic proxy: the destination and parameters are fixed here, so exposing it
//! on a trusted LAN does not turn Core into an SSRF door. The Census service needs no secret and
//! the address only leaves the controller when an installer explicitly presses Find address.

use crate::driver::host::HttpRequest;
use crate::transport::Http;
use serde::Serialize;
use serde_json::Value;

const ENDPOINT: &str =
    "https://geocoding.geo.census.gov/geocoder/locations/onelineaddress";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AddressMatch {
    pub address: String,
    pub latitude: f64,
    pub longitude: f64,
}

/// Resolve one U.S. street address using the Census Bureau's public current address benchmark.
pub fn census(address: &str) -> Result<Vec<AddressMatch>, String> {
    let address = address.trim();
    if address.chars().count() < 5 {
        return Err("enter a complete U.S. street address".into());
    }
    // The public one-line form documents the same ceiling. Refusing locally also bounds URLs and
    // prevents somebody pasting a paragraph into what is intentionally a single lookup.
    if address.chars().count() > 100 {
        return Err("a Census address must be at most 100 characters".into());
    }

    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("address", address)
        .append_pair("benchmark", "Public_AR_Current")
        .append_pair("format", "json")
        .finish();
    let response = Http::request(&HttpRequest::new("GET", format!("{ENDPOINT}?{query}")))
        .map_err(|error| format!("Census geocoder unavailable: {error}"))?;
    if response.status != 200 {
        return Err(format!(
            "Census geocoder returned HTTP {}",
            response.status
        ));
    }
    parse(&response.body)
}

fn parse(body: &str) -> Result<Vec<AddressMatch>, String> {
    let answer: Value = serde_json::from_str(body)
        .map_err(|error| format!("Census geocoder returned invalid JSON: {error}"))?;
    let rows = answer
        .pointer("/result/addressMatches")
        .and_then(Value::as_array)
        .ok_or_else(|| "Census geocoder returned an unfamiliar response".to_string())?;

    Ok(rows
        .iter()
        .filter_map(|row| {
            let address = row.get("matchedAddress")?.as_str()?.trim();
            let latitude = row.pointer("/coordinates/y")?.as_f64()?;
            let longitude = row.pointer("/coordinates/x")?.as_f64()?;
            if address.is_empty()
                || !(-90.0..=90.0).contains(&latitude)
                || !(-180.0..=180.0).contains(&longitude)
            {
                return None;
            }
            Some(AddressMatch {
                address: address.to_string(),
                latitude,
                longitude,
            })
        })
        .take(8)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_census_matches_and_ignores_malformed_rows() {
        let body = r#"{
          "result": { "addressMatches": [
            {
              "matchedAddress": "4600 SILVER HILL RD, WASHINGTON, DC, 20233",
              "coordinates": { "x": -76.9274872423, "y": 38.8460162239 }
            },
            { "matchedAddress": "missing coordinates" }
          ] }
        }"#;
        assert_eq!(
            parse(body).unwrap(),
            vec![AddressMatch {
                address: "4600 SILVER HILL RD, WASHINGTON, DC, 20233".into(),
                latitude: 38.8460162239,
                longitude: -76.9274872423,
            }]
        );
    }

    #[test]
    fn refuses_a_response_without_the_documented_result_shape() {
        assert!(parse(r#"{"result":{}}"#).is_err());
    }
}
