//! [`Target`]: which delivery system one [`crate::Attempt`] is directed at.

use serde::{Deserialize, Serialize};

/// A delivery system this crate ships (or plans to ship) an adapter for.
///
/// `#[non_exhaustive]`: a new provider is an addition, not a breaking
/// change to code that already matches on this enum by name — callers
/// that want to be exhaustive about only the providers they handle should
/// match the ones they care about and fall through to a default arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Provider {
    /// A RADIS-conformant consumer's out-of-band invalidation endpoint.
    /// The only adapter in this workspace implemented against a real
    /// wire protocol — see `adapters/radis`.
    Radis,
    /// Cloudflare, purging by cache tag.
    Cloudflare,
    /// Fastly, purging by surrogate key.
    Fastly,
    /// Amazon CloudFront, via `CreateInvalidation`.
    Cloudfront,
    /// Akamai's Fast Purge / CCU API family.
    Akamai,
    /// bunny.net Pull Zone tag purge. The locator identifies the Pull Zone.
    Bunny,
    /// Myra cache clearing. The locator identifies the configured domain.
    Myra,
    /// An operator-defined delivery endpoint; name it precisely in the locator.
    /// This identity makes no claim about its protocol or completion semantics.
    Custom,
}

impl Provider {
    /// A short, stable, lowercase name — the same spelling
    /// [`serde`]'s `snake_case` rendering uses, for callers that want one
    /// without reaching for serde.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Radis => "radis",
            Self::Cloudflare => "cloudflare",
            Self::Fastly => "fastly",
            Self::Cloudfront => "cloudfront",
            Self::Akamai => "akamai",
            Self::Bunny => "bunny",
            Self::Myra => "myra",
            Self::Custom => "custom",
        }
    }
}

impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which delivery system one [`crate::Attempt`] is directed at, and where.
///
/// `locator` is deliberately adapter-defined free text rather than a
/// single typed field: what identifies "where to act" is a RADIS
/// consumer's URL for one provider, a Cloudflare zone id for another, and
/// a CloudFront distribution id for a third. Forcing one shape onto all of
/// them would either lose information or invent structure this crate has
/// no business inventing. Each adapter documents what it expects here.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Target {
    /// Which delivery system this is.
    pub provider: Provider,
    /// Adapter-defined locator — see the adapter's own documentation for
    /// what this must contain.
    pub locator: String,
}

impl Target {
    /// Construct a target for `provider` at `locator`.
    #[must_use]
    pub fn new(provider: Provider, locator: impl Into<String>) -> Self {
        Self {
            provider,
            locator: locator.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_as_str_matches_its_serde_rendering() {
        for p in [
            Provider::Radis,
            Provider::Cloudflare,
            Provider::Fastly,
            Provider::Cloudfront,
            Provider::Akamai,
            Provider::Bunny,
            Provider::Myra,
            Provider::Custom,
        ] {
            let json = serde_json::to_string(&p).unwrap();
            assert_eq!(json, format!("\"{}\"", p.as_str()));
        }
    }

    #[test]
    fn a_target_keeps_its_locator_verbatim() {
        let t = Target::new(
            Provider::Radis,
            "https://edge.example/.well-known/radis/invalidate",
        );
        assert_eq!(
            t.locator,
            "https://edge.example/.well-known/radis/invalidate"
        );
    }
}
