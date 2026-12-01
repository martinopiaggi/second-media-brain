use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Milliseconds since the Unix epoch. Written the way JavaScript's `Date.toISOString()` writes it, so files made by
/// the Node server and by this crate are identical: `2026-10-29T11:09:27.896Z`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Millis(pub i64);

impl Millis {
    pub fn now() -> Self {
        Millis(jiff::Timestamp::now().as_millisecond())
    }

    pub fn to_iso(self) -> Option<String> {
        let timestamp = jiff::Timestamp::from_millisecond(self.0).ok()?;
        let seconds = timestamp.strftime("%Y-%m-%dT%H:%M:%S");
        Some(format!("{seconds}.{:03}Z", self.0.rem_euclid(1000)))
    }

    pub fn parse(text: &str) -> Option<Self> {
        let timestamp: jiff::Timestamp = text.parse().ok()?;
        Some(Millis(timestamp.as_millisecond()))
    }
}

impl fmt::Display for Millis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.to_iso() {
            Some(iso) => f.write_str(&iso),
            None => write!(f, "{} ms", self.0),
        }
    }
}

impl Serialize for Millis {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let iso = self.to_iso().ok_or_else(|| {
            serde::ser::Error::custom(format!("{} ms is outside the dates a timestamp can hold", self.0))
        })?;
        serializer.serialize_str(&iso)
    }
}

impl<'de> Deserialize<'de> for Millis {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Millis::parse(&text).ok_or_else(|| de::Error::custom(format!("{text:?} is not an ISO 8601 timestamp")))
    }
}

#[cfg(test)]
mod tests {
    use super::Millis;

    #[test]
    fn writes_what_javascript_writes() {
        // expected values come from node -e "new Date(ms).toISOString()"
        let cases = [
            (1793272167896, "2026-10-29T11:09:27.896Z"),
            (1794868805000, "2026-11-16T22:40:05.000Z"),
            (0, "1970-01-01T00:00:00.000Z"),
            (-1, "1969-12-31T23:59:59.999Z"),
        ];
        for (ms, iso) in cases {
            assert_eq!(Millis(ms).to_iso().as_deref(), Some(iso));
            assert_eq!(Millis::parse(iso), Some(Millis(ms)));
        }
    }

    #[test]
    fn reads_timestamps_written_with_less_precision_or_an_offset() {
        assert_eq!(Millis::parse("2026-11-16T22:40:05Z"), Some(Millis(1794868805000)));
        assert_eq!(Millis::parse("2026-11-16T23:40:05.189+01:00"), Some(Millis(1794868805189)));
        assert_eq!(Millis::parse("16/11/2026"), None);
    }
}
