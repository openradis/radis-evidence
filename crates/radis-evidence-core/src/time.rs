//! A recorded instant, and nothing more.
//!
//! Every timestamp in this crate is a count of milliseconds since the Unix
//! epoch, rendered as RFC 3339 only at the boundary (`Display`,
//! `Serialize`). The distinction matters more here than it usually does:
//! RFC 3339 rendering is not order-preserving under string comparison —
//! trailing zero-second fractions get trimmed inconsistently across
//! renderers, so `"…:13.5Z"` can sort *after* `"…:13.52Z"` as strings even
//! though it happened first. A durable-evidence crate cannot afford to let
//! its own display format silently become the thing callers compare by.
//! The integer is the fact; the string is a view of it.

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Milliseconds since the Unix epoch, saturating at `0` for a clock set
/// before it.
#[must_use]
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Format `unix_millis` as RFC 3339 in UTC.
///
/// # Errors
/// Returns an error when the timestamp is outside the renderer's range.
/// An unrepresentable instant is never substituted with the Unix epoch.
pub fn rfc3339(unix_millis: u64) -> Result<String, String> {
    let ms = i64::try_from(unix_millis).map_err(|e| e.to_string())?;
    jiff::Timestamp::from_millisecond(ms)
        .map(|ts| ts.to_string())
        .map_err(|e| e.to_string())
}

/// A recorded instant: milliseconds since the Unix epoch under the hood,
/// RFC 3339 at the edges. See the module docs for why this is a distinct
/// type rather than a bare `u64` or a bare `String`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant(u64);

impl Instant {
    /// Record an instant from milliseconds since the Unix epoch.
    /// Values outside the RFC 3339 renderer's range can be compared in
    /// memory, but serialization and durable recording reject them.
    #[must_use]
    pub const fn from_millis(ms: u64) -> Self {
        Self(ms)
    }

    /// This instant, right now.
    #[must_use]
    pub fn now() -> Self {
        Self(now_millis())
    }

    /// Milliseconds since the Unix epoch — the canonical value, and what
    /// any durable store should persist.
    #[must_use]
    pub const fn as_millis(self) -> u64 {
        self.0
    }
}

impl fmt::Display for Instant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match rfc3339(self.0) {
            Ok(rendered) => f.write_str(&rendered),
            Err(_) => write!(
                f,
                "{} milliseconds since Unix epoch (outside RFC 3339 range)",
                self.0
            ),
        }
    }
}

impl Serialize for Instant {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let rendered = rfc3339(self.0).map_err(serde::ser::Error::custom)?;
        s.serialize_str(&rendered)
    }
}

impl<'de> Deserialize<'de> for Instant {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        let ts: jiff::Timestamp = raw.parse().map_err(serde::de::Error::custom)?;
        let ms = u64::try_from(ts.as_millisecond()).map_err(serde::de::Error::custom)?;
        if ts.as_nanosecond() < 0 || ts.as_nanosecond() % 1_000_000 != 0 {
            return Err(serde::de::Error::custom(
                "instant must be nonnegative whole milliseconds",
            ));
        }
        Ok(Self(ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_renders_a_known_instant() {
        assert_eq!(
            rfc3339(1_787_654_537_281).unwrap(),
            "2026-08-25T10:42:17.281Z"
        );
        assert_eq!(
            Instant::from_millis(1_787_654_537_281).to_string(),
            "2026-08-25T10:42:17.281Z"
        );
    }

    #[test]
    fn instants_order_by_time_even_where_their_renderings_would_not() {
        // The pairs below are only interesting because comparing the
        // *rendered strings* would get them backwards: jiff omits a
        // fractional part entirely at zero milliseconds and trims
        // trailing zeros otherwise. Comparing the underlying integers
        // never has this problem, which is the entire reason `Instant`
        // stores one.
        let cases = [
            (1_787_654_537_500u64, 1_787_654_537_520u64),
            (1_787_654_537_000, 1_787_654_537_001),
            (1_787_654_537_100, 1_787_654_537_120),
        ];
        for (earlier_ms, later_ms) in cases {
            let earlier = Instant::from_millis(earlier_ms);
            let later = Instant::from_millis(later_ms);
            assert!(earlier < later, "{earlier} must sort before {later}");
        }
    }

    #[test]
    fn an_instant_serializes_as_rfc3339_and_deserializes_back() {
        let i = Instant::from_millis(1_787_654_537_281);
        let json = serde_json::to_string(&i).unwrap();
        assert_eq!(json, "\"2026-08-25T10:42:17.281Z\"");
        let back: Instant = serde_json::from_str(&json).unwrap();
        assert_eq!(back, i);
    }

    #[test]
    fn unrepresentable_instants_are_rejected_without_substitution() {
        for ms in [u64::MAX, i64::MAX as u64] {
            let instant = Instant::from_millis(ms);
            assert!(serde_json::to_string(&instant).is_err());
            assert!(rfc3339(ms).is_err());
            assert!(instant.to_string().contains(&ms.to_string()));
        }
        for text in [
            "1969-12-31T23:59:59Z",
            "1969-12-31T23:59:59.999999Z",
            "2026-01-01T00:00:00.000001Z",
        ] {
            assert!(serde_json::from_value::<Instant>(serde_json::json!(text)).is_err());
        }
    }
}
