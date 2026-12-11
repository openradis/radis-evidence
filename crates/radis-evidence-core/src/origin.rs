//! A normalized URI origin: the scope an [`crate::Intent`] applies to.
//!
//! A group or tag identifier is opaque and meaningless on its own —
//! `"product:42"` names nothing in particular until you know *whose*
//! `product:42` it is. RADIS's delivery profile makes this explicit
//! (§3.3.3, §7.2: group names are scoped to a URI origin), and the same
//! is true generically: any two delivery systems can independently invent
//! the tag `"product:42"` for unrelated content. An [`Origin`] is what
//! turns a bare tag into something a reader could actually go check.
//!
//! Normalization (lowercase scheme and host, default port omitted) exists
//! so that two spellings of the same origin — `https://Shop.Example` and
//! `https://shop.example:443` — compare equal and dedupe correctly in
//! evidence, rather than silently producing two unrelated-looking records
//! for the same scope.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A URI origin — `scheme "://" host [ ":" port ]`, and nothing else —
/// normalized to lowercase scheme and host with any default port omitted.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Origin(String);

impl TryFrom<String> for Origin {
    type Error = OriginError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

/// Why a string could not be parsed as a bare URI origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OriginError {
    /// The input does not parse as a URL at all.
    NotAUrl,
    /// The scheme is not `http` or `https`. Nothing in this crate's model
    /// is scheme-specific, but every adapter it ships with targets HTTP
    /// delivery systems, and accepting an arbitrary scheme here would
    /// invite origins no adapter could ever act on.
    UnsupportedScheme,
    /// The URL carries `user:pass@` userinfo, which is not part of a URI
    /// origin (RFC 9110 §4.3.1) and has no business appearing in one —
    /// credentials belong in an adapter's own configuration, never in a
    /// value that gets written into a durable evidence record.
    HasUserinfo,
    /// The URL has no host component.
    NoHost,
    /// The URL carries a path beyond an empty or bare `/`, a query, or a
    /// fragment — an origin is scheme and authority only.
    HasPathQueryOrFragment,
}

impl fmt::Display for OriginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::NotAUrl => "not a URL",
            Self::UnsupportedScheme => "scheme must be http or https",
            Self::HasUserinfo => "must not carry userinfo (user:pass@)",
            Self::NoHost => "has no host",
            Self::HasPathQueryOrFragment => "must be scheme and authority only",
        };
        write!(f, "not a bare URI origin: {msg}")
    }
}

impl std::error::Error for OriginError {}

impl Origin {
    /// Parse and normalize a bare URI origin.
    ///
    /// # Errors
    ///
    /// See [`OriginError`] for every way this can be rejected.
    pub fn parse(raw: &str) -> Result<Self, OriginError> {
        // Inspect the URI spelling before normalization: a URL parser
        // can erase dot-segment paths or reinterpret noncanonical IPv4.
        if raw.contains('#') {
            return Err(OriginError::HasPathQueryOrFragment);
        }
        let uri: http::Uri = raw.parse().map_err(|_| OriginError::NotAUrl)?;
        let scheme = uri
            .scheme_str()
            .ok_or(OriginError::NotAUrl)?
            .to_ascii_lowercase();
        let default_port = match scheme.as_str() {
            "http" => 80,
            "https" => 443,
            _ => return Err(OriginError::UnsupportedScheme),
        };
        let authority = uri.authority().ok_or(OriginError::NoHost)?;
        if authority.as_str().contains('@') {
            return Err(OriginError::HasUserinfo);
        }
        if !matches!(uri.path(), "" | "/") || uri.query().is_some() {
            return Err(OriginError::HasPathQueryOrFragment);
        }
        let host = authority.host();
        if host.is_empty() {
            return Err(OriginError::NoHost);
        }
        let port_text = authority.as_str().get(host.len() + 1..).unwrap_or("");
        let mut out = format!("{scheme}://{}", host.to_ascii_lowercase());
        if !port_text.is_empty() {
            if !port_text.bytes().all(|b| b.is_ascii_digit()) {
                return Err(OriginError::NotAUrl);
            }
            let port: u16 = port_text.parse().map_err(|_| OriginError::NotAUrl)?;
            if port != default_port {
                out.push(':');
                out.push_str(&port.to_string());
            }
        }
        Ok(Self(out))
    }

    /// The normalized origin, as it should be stored and compared.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_bare_scheme_and_authority() {
        assert_eq!(
            Origin::parse("https://shop.example").unwrap().as_str(),
            "https://shop.example"
        );
        assert_eq!(
            Origin::parse("https://shop.example/").unwrap().as_str(),
            "https://shop.example"
        );
    }

    #[test]
    fn normalizes_case_and_omits_the_default_port() {
        assert_eq!(
            Origin::parse("https://Shop.Example:443").unwrap().as_str(),
            "https://shop.example"
        );
        assert_eq!(
            Origin::parse("HTTP://Shop.Example:80").unwrap().as_str(),
            "http://shop.example"
        );
        assert_eq!(
            Origin::parse("https://shop.example:8443").unwrap().as_str(),
            "https://shop.example:8443"
        );
    }

    #[test]
    fn two_spellings_of_the_same_origin_normalize_equal() {
        let a = Origin::parse("HTTPS://Shop.Example:443").unwrap();
        let b = Origin::parse("https://shop.example").unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn rejects_anything_beyond_scheme_and_authority() {
        for bad in [
            "shop.example",
            "https://",
            "https://shop.example/path",
            "https://shop.example?x=1",
            "https://shop.example/#frag",
            "https://user@shop.example",
            "https://user:pass@shop.example",
            "ftp://shop.example",
            "not a url at all",
            "",
        ] {
            assert!(Origin::parse(bad).is_err(), "{bad:?} must be rejected");
        }
    }
    #[test]
    fn serialized_origins_use_the_same_validation_as_constructor_input() {
        for bad in [
            "https://user:password@example.test/private",
            "https://example.test/a/..",
            "https://example.test?x=1",
            "http://example.test:99999",
            "http://example.test:+80",
        ] {
            assert!(Origin::parse(bad).is_err(), "{bad}");
            assert!(
                serde_json::from_str::<Origin>(&serde_json::to_string(bad).unwrap()).is_err(),
                "{bad}"
            );
        }
        for (raw, expected) in [
            ("HTTPS://EXAMPLE.TEST:443/", "https://example.test"),
            ("http://127.1", "http://127.1"),
            ("http://0x7f000001", "http://0x7f000001"),
            ("https://[::1]:443", "https://[::1]"),
            ("https://example.test.", "https://example.test."),
        ] {
            let origin: Origin =
                serde_json::from_str(&serde_json::to_string(raw).unwrap()).unwrap();
            assert_eq!(origin.as_str(), expected);
            assert_eq!(origin, Origin::parse(raw).unwrap());
        }
    }
}
