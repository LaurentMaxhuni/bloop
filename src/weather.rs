//! Weather for the notch's Now slide. Off unless the user turns it on.
//!
//! Two HTTPS requests, both without an account or key:
//! - `locate`: an approximate place from the computer's public IP address (ipapi.co), done
//!   when weather is switched on or the user asks to refresh it. The result is kept in the
//!   settings, so it isn't repeated on every start.
//! - `current`: the current conditions for that place from Open-Meteo, at most every
//!   [`REFRESH`] and only while the Now slide is on screen.
//!
//! Replies are size-capped and parsed into plain numbers; nothing else is sent.

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How long a reading stays fresh before the Now slide asks again.
pub const REFRESH: Duration = Duration::from_secs(30 * 60);
const LOCATE_URL: &str = "https://ipapi.co/json/";
const FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";
/// Both replies are a few hundred bytes.
const MAX_REPLY: usize = 16 * 1024;

/// Where the weather is for: an approximate place, never more precise than a city.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub latitude: f64,
    pub longitude: f64,
    pub city: String,
}

/// The current conditions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Weather {
    /// Degrees Celsius.
    pub temperature: f32,
    /// WMO weather interpretation code (see [`describe`]).
    pub code: u8,
    pub day: bool,
}

impl Weather {
    /// The temperature rounded, in Celsius or Fahrenheit.
    pub fn degrees(&self, fahrenheit: bool) -> String {
        let t = if fahrenheit {
            self.temperature * 9.0 / 5.0 + 32.0
        } else {
            self.temperature
        };
        format!("{:.0}°", t)
    }
}

/// A short description and a symbol for a WMO weather code.
pub fn describe(code: u8, day: bool) -> (&'static str, &'static str) {
    match code {
        0 if day => ("Clear", "☀"),
        0 => ("Clear", "☾"),
        1 | 2 => ("Partly cloudy", if day { "⛅" } else { "☁" }),
        3 => ("Cloudy", "☁"),
        45 | 48 => ("Fog", "≋"),
        51 | 53 | 55 | 56 | 57 => ("Drizzle", "☂"),
        61 | 63 | 65 | 66 | 67 | 80 | 81 | 82 => ("Rain", "☂"),
        71 | 73 | 75 | 77 | 85 | 86 => ("Snow", "❄"),
        95 | 96 | 99 => ("Thunderstorm", "⚡"),
        _ => ("Unknown", "·"),
    }
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .user_agent(concat!("bloop/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())
}

async fn get_capped(url: reqwest::Url) -> Result<Vec<u8>, String> {
    let mut response = client()?
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Weather is unavailable: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("Weather is unavailable ({}).", response.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("Weather is unavailable: {e}"))?
    {
        if body.len() + chunk.len() > MAX_REPLY {
            return Err("Weather reply was too large.".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Finds the approximate place of this computer's public IP address.
pub async fn locate() -> Result<Place, String> {
    let url = reqwest::Url::parse(LOCATE_URL).map_err(|e| e.to_string())?;
    parse_place(&get_capped(url).await?)
}

/// The current weather at `place`.
pub async fn current(place: &Place) -> Result<Weather, String> {
    let mut url = reqwest::Url::parse(FORECAST_URL).map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        // Two decimals (about 1 km) is all a forecast needs.
        .append_pair("latitude", &format!("{:.2}", place.latitude))
        .append_pair("longitude", &format!("{:.2}", place.longitude))
        .append_pair("current", "temperature_2m,weather_code,is_day");
    parse_weather(&get_capped(url).await?)
}

fn valid(latitude: f64, longitude: f64) -> bool {
    latitude.is_finite()
        && longitude.is_finite()
        && (-90.0..=90.0).contains(&latitude)
        && (-180.0..=180.0).contains(&longitude)
}

fn parse_place(body: &[u8]) -> Result<Place, String> {
    #[derive(Deserialize)]
    struct Reply {
        latitude: Option<f64>,
        longitude: Option<f64>,
        city: Option<String>,
        #[serde(default)]
        error: bool,
        reason: Option<String>,
    }
    let reply: Reply =
        serde_json::from_slice(body).map_err(|_| "Couldn't read the location reply.".to_owned())?;
    if reply.error {
        return Err(format!(
            "Couldn't find your location: {}",
            reply.reason.unwrap_or_else(|| "unknown error".into())
        ));
    }
    let (Some(latitude), Some(longitude)) = (reply.latitude, reply.longitude) else {
        return Err("Couldn't find your location.".into());
    };
    if !valid(latitude, longitude) {
        return Err("Couldn't find your location.".into());
    }
    let city: String = reply
        .city
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    Ok(Place {
        latitude,
        longitude,
        city,
    })
}

fn parse_weather(body: &[u8]) -> Result<Weather, String> {
    #[derive(Deserialize)]
    struct Current {
        temperature_2m: f32,
        weather_code: u16,
        is_day: u8,
    }
    #[derive(Deserialize)]
    struct Reply {
        current: Current,
    }
    let reply: Reply =
        serde_json::from_slice(body).map_err(|_| "Couldn't read the weather reply.".to_owned())?;
    let c = reply.current;
    if !c.temperature_2m.is_finite() || !(-100.0..=70.0).contains(&c.temperature_2m) {
        return Err("The weather reply made no sense.".into());
    }
    Ok(Weather {
        temperature: c.temperature_2m,
        code: u8::try_from(c.weather_code).unwrap_or(u8::MAX),
        day: c.is_day != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_place_and_rejects_errors_and_nonsense() {
        let place = parse_place(
            br#"{"ip":"x","city":"Vienna","latitude":48.2085,"longitude":16.3721,"country":"AT"}"#,
        )
        .unwrap();
        assert_eq!(place.city, "Vienna");
        assert!((place.latitude - 48.2085).abs() < 1e-9);
        assert!(
            parse_place(br#"{"error":true,"reason":"RateLimited"}"#)
                .unwrap_err()
                .contains("RateLimited")
        );
        assert!(parse_place(br#"{"latitude":123.0,"longitude":0.0}"#).is_err());
        assert!(parse_place(br#"{"city":"Nowhere"}"#).is_err());
        assert!(parse_place(b"<html>").is_err());
        // A missing city is fine; control characters never reach the UI.
        let odd = parse_place(br#"{"city":"Wi\u0007en","latitude":1,"longitude":2}"#).unwrap();
        assert_eq!(odd.city, "Wien");
    }

    #[test]
    fn reads_current_weather() {
        let w = parse_weather(
            br#"{"latitude":48.2,"current":{"time":"2026-12-01T15:00","interval":900,"temperature_2m":3.4,"weather_code":61,"is_day":1}}"#,
        )
        .unwrap();
        assert_eq!(w.code, 61);
        assert!(w.day);
        assert_eq!(w.degrees(false), "3°");
        assert_eq!(w.degrees(true), "38°");
        assert_eq!(describe(w.code, w.day).0, "Rain");
        assert!(
            parse_weather(br#"{"current":{"temperature_2m":999,"weather_code":0,"is_day":1}}"#)
                .is_err()
        );
        assert!(parse_weather(b"{}").is_err());
    }

    /// Asks the real services once (spends a request on each).
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn live_services_answer() {
        let place = locate().await.expect("location");
        println!("place: {place:?}");
        let weather = current(&place).await.expect("weather");
        println!(
            "weather: {weather:?} {:?}",
            describe(weather.code, weather.day)
        );
    }

    #[test]
    fn every_code_has_a_description() {
        for code in 0..=u8::MAX {
            let (label, symbol) = describe(code, code % 2 == 0);
            assert!(!label.is_empty() && !symbol.is_empty());
        }
        assert_eq!(describe(0, false).1, "☾");
        assert_eq!(describe(95, true).0, "Thunderstorm");
    }
}
