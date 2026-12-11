//! `radis-evidence-adapter-radis`: radis-evidence's adapter for a
//! RADIS-conformant consumer's out-of-band invalidation endpoint.
//!
//! # Why this is the one real adapter
//!
//! RADIS's delivery profile defines its out-of-band invalidation
//! endpoint's success status unusually precisely: an exact `204 No
//! Content` on `POST /.well-known/radis/invalidate` is not "accepted,
//! will apply shortly." A conformant consumer MUST have already applied
//! the invalidation before writing that status: a request received after
//! acknowledgment cannot reuse an invalidated representation without
//! successful revalidation. An origin response already in flight may finish
//! its original request; this is not a drain of outstanding responses.
//! This crate speaks the RADIS wire protocol directly, while evidence
//! about a vendor CDN purge instead comes from translating `radis-vendor`'s
//! own outcome types (see `adapters/radis-vendor`), never from an HTTP
//! client this crate carries itself. See `docs/ASSURANCE-LEVELS.md` for
//! the comparison.
//!
//! This crate is a radis-evidence adapter, not part of RADIS and not
//! endorsed by it. It is a client of the wire contract the delivery
//! profile publishes, in the same relationship any other conformant
//! caller has to it.
//!
//! # What one attempt does
//!
//! One [`RadisAdapter::call`] invocation makes exactly one `POST` to the
//! configured target, carrying `Cache-Group-Invalidation` (built from
//! [`radis_evidence_core::Intent::groups`]) and `RADIS-Invalidation-Origin`
//! (built from [`radis_evidence_core::Intent::origin`]), and an
//! `Authorization: Bearer` header if a token was configured. It then
//! classifies the response:
//!
//! | Response | Evidence recorded |
//! | --- | --- |
//! | Exactly `204` | [`EvidenceKind::FenceAcknowledged`] — the strongest level this crate models |
//! | Any other status, including another `2xx` or a redirect | [`EvidenceKind::AttemptFailed`] — the profile attaches the fence to that one status and nothing else |
//! | No response at all (timeout, connection refused, TLS failure) | [`EvidenceKind::AttemptFailed`] |
//!
//! Redirects are never followed (the underlying `ureq` agent is built
//! with `redirects(0)`): the profile's promise attaches to a `204` from
//! `target` itself, and transparently following a `3xx` could let a
//! misrouted or compromised downstream produce an observed `204` this
//! adapter never actually received from the configured target — the same
//! reasoning `radis-check` applies to
//! their own HTTP clients.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod sf;

use std::time::Duration;

use radis_evidence_core::{Adapter, AdapterError, Attempt, EvidenceKind, Intent, Provider, Target};

/// The default request timeout, if none is configured.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// An adapter for one RADIS-conformant consumer's out-of-band
/// invalidation endpoint.
///
/// `Target::locator` must be the endpoint's full URL, e.g.
/// `"https://edge.example/.well-known/radis/invalidate"`.
pub struct RadisAdapter {
    token: Option<String>,
    agent: ureq::Agent,
}

impl RadisAdapter {
    /// Build an adapter that presents no `Authorization` header — for a
    /// target that does not require one (delivery-profile §5.4 makes
    /// authentication a MUST for a production deployment, but nothing
    /// stops a local or test consumer from running without it).
    #[must_use]
    pub fn without_auth() -> Self {
        Self::build(None, DEFAULT_TIMEOUT)
    }

    /// Build an adapter that presents `token` as an `Authorization:
    /// Bearer` credential on every request.
    #[must_use]
    pub fn with_token(token: impl Into<String>) -> Self {
        Self::build(Some(token.into()), DEFAULT_TIMEOUT)
    }

    /// Override the per-request timeout (default: [`DEFAULT_TIMEOUT`]).
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.agent = build_agent(timeout);
        self
    }

    fn build(token: Option<String>, timeout: Duration) -> Self {
        Self {
            token,
            agent: build_agent(timeout),
        }
    }
}

fn build_agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        // See the crate docs' "What one attempt does": a followed
        // redirect must never be allowed to manufacture an observed 204
        // that did not come from the configured target.
        .redirects(0)
        .timeout(timeout)
        .build()
}

impl Adapter for RadisAdapter {
    fn provider(&self) -> Provider {
        Provider::Radis
    }

    fn validate(&self, intent: &Intent, target: &Target) -> Result<(), AdapterError> {
        intent
            .validate()
            .map_err(|error| AdapterError::InvalidIntent {
                reason: error.to_string(),
            })?;
        if target.provider != Provider::Radis {
            return Err(AdapterError::WrongTarget {
                expected: Provider::Radis,
                got: target.provider,
            });
        }
        // Use the HTTP client's own URL parser, without making a request.
        // A successful status on a different route is not RADIS evidence.
        let parsed = self
            .agent
            .post(&target.locator)
            .request_url()
            .map_err(|_| AdapterError::InvalidTarget {
                reason: "expected an absolute HTTP(S) invalidation endpoint URL".into(),
            })?;
        let url = parsed.as_url();
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || url.path() != "/.well-known/radis/invalidate"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(AdapterError::InvalidTarget {
                reason:
                    "expected /.well-known/radis/invalidate without userinfo, query or fragment"
                        .into(),
            });
        }
        // Encoding failures belong here, not in `call`: an intent this
        // adapter cannot represent on the wire means no attempt should be
        // recorded at all, the same as a misrouted target.
        sf::cache_group_invalidation_value(&intent.groups)?;
        sf::sf_string(intent.origin.as_str())?;
        Ok(())
    }

    fn call(&self, intent: &Intent, target: &Target, attempt: &mut Attempt) {
        // Preserve the boundary for direct trait callers as well as pipeline
        // users, which validate before recording an attempt.
        if let Err(error) = self.validate(intent, target) {
            attempt.record(EvidenceKind::AttemptFailed {
                detail: error.to_string(),
            });
            return;
        }
        // `validate` already proved both of these encode cleanly for this
        // exact `intent`, which does not change between the two calls —
        // see `crate::pipeline::execute`'s fixed ordering.
        let group_header = sf::cache_group_invalidation_value(&intent.groups)
            .expect("validate already confirmed this intent encodes cleanly");
        let origin_header = sf::sf_string(intent.origin.as_str())
            .expect("validate already confirmed this intent encodes cleanly");

        let mut request = self
            .agent
            .post(&target.locator)
            .set("cache-group-invalidation", &group_header)
            .set("radis-invalidation-origin", &origin_header);
        if let Some(token) = &self.token {
            request = request.set("authorization", &format!("Bearer {token}"));
        }

        match request.call() {
            Ok(response) => {
                let status = response.status();
                if status == 204 {
                    attempt.record(EvidenceKind::FenceAcknowledged {
                        detail: Some(format!(
                            "downstream answered exactly 204 at {} (delivery-profile §5.3.1)",
                            target.locator
                        )),
                    });
                } else {
                    attempt.record(EvidenceKind::AttemptFailed {
                        detail: format!(
                            "downstream answered {status}, not 204; delivery-profile §5.3.1 \
                             attaches the fence only to an exact 204"
                        ),
                    });
                }
            }
            Err(ureq::Error::Status(code, _)) => {
                attempt.record(EvidenceKind::AttemptFailed {
                    detail: format!("downstream answered {code}, not 204"),
                });
            }
            Err(ureq::Error::Transport(t)) => {
                attempt.record(EvidenceKind::AttemptFailed {
                    detail: format!("transport error: {}", describe(&t)),
                });
            }
        }
    }
}

/// A short, storable description of a transport failure. `ureq`'s own
/// `Display` for a transport error can embed the request URL, and an
/// evidence record is something somebody else may read later; keeping the
/// description categorical avoids widening what gets persisted.
fn describe(t: &ureq::Transport) -> String {
    use std::error::Error as _;
    match t.kind() {
        ureq::ErrorKind::Dns => "DNS resolution failed".to_string(),
        ureq::ErrorKind::ConnectionFailed => "connection failed".to_string(),
        ureq::ErrorKind::Io => t
            .source()
            .map_or_else(|| "I/O error".to_string(), |e| format!("I/O error: {e}")),
        _ => "transport error".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use radis_evidence_core::{Assurance, Origin, ProviderLevel};
    use std::sync::mpsc;
    use std::time::Duration as StdDuration;

    #[test]
    fn a_wrong_locator_is_rejected_before_an_attempt_or_network_call() {
        let adapter = RadisAdapter::without_auth();
        for locator in [
            "http://127.0.0.1:9/noop",
            "/.well-known/radis/invalidate",
            "ftp://example.test/.well-known/radis/invalidate",
            "http://user:secret@example.test/.well-known/radis/invalidate",
            "https://example.test/.well-known/radis/invalidate?secret=value",
            "https://example.test/.well-known/radis/invalidate#fragment",
            "https://example.test/.well-known/radis/invalidate/",
        ] {
            let target = Target::new(Provider::Radis, locator);
            assert!(
                matches!(
                    adapter.validate(&intent(), &target),
                    Err(AdapterError::InvalidTarget { .. })
                ),
                "{locator}"
            );
            let mut attempt = Attempt::new(&intent(), target.clone()).unwrap();
            adapter.call(&intent(), &target, &mut attempt);
            assert_ne!(
                attempt.assurance().provider_level(),
                Some(ProviderLevel::FenceAcknowledged)
            );
        }
        let target = Target::new(
            Provider::Radis,
            "https://example.test/.well-known/radis/invalidate",
        );
        assert!(adapter.validate(&intent(), &target).is_ok());
    }

    fn intent() -> Intent {
        Intent::new(
            Origin::parse("https://shop.example").unwrap(),
            vec!["product:42".into(), "price-list:eu".into()],
        )
        .unwrap()
    }

    /// Drive `adapter` exactly the way `radis_evidence_core::pipeline::execute`
    /// does — validate, begin an `Attempt`, then call — without a real
    /// `Recorder` in the loop, so adapter tests can assert on the
    /// resulting evidence directly.
    fn attempt_via(adapter: &RadisAdapter, intent: &Intent, target: &Target) -> Attempt {
        adapter.validate(intent, target).unwrap();
        let mut attempt = Attempt::new(intent, target.clone()).unwrap();
        adapter.call(intent, target, &mut attempt);
        attempt
    }

    /// Serve exactly one request with `status`, recording the headers it
    /// saw, then shut down. Returns the bound URL and a receiver for the
    /// header dump.
    fn one_shot_server(status: u16) -> (String, mpsc::Receiver<Vec<String>>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = match server.server_addr() {
            tiny_http::ListenAddr::IP(addr) => addr.port(),
            _ => unreachable!("tiny_http always binds an IP address for http://"),
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(mut request) = server.recv() {
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                let headers = request
                    .headers()
                    .iter()
                    .map(|h| format!("{}: {}", h.field.as_str().as_str(), h.value.as_str()))
                    .collect();
                let _ = tx.send(headers);
                let _ = request.respond(tiny_http::Response::empty(status));
            }
        });
        (
            format!("http://127.0.0.1:{port}/.well-known/radis/invalidate"),
            rx,
        )
    }

    #[test]
    fn an_exact_204_is_recorded_as_fence_acknowledged() {
        let (url, headers) = one_shot_server(204);
        let adapter = RadisAdapter::without_auth();
        let target = Target::new(Provider::Radis, url);

        let attempt = attempt_via(&adapter, &intent(), &target);

        assert_eq!(
            attempt.assurance().provider_level(),
            Some(ProviderLevel::FenceAcknowledged)
        );
        let seen = headers.recv_timeout(StdDuration::from_secs(2)).unwrap();
        assert!(seen.iter().any(|h| {
            h.to_ascii_lowercase()
                .starts_with("cache-group-invalidation:")
        }));
        assert!(seen.iter().any(|h| {
            h.to_ascii_lowercase()
                .starts_with("radis-invalidation-origin:")
        }));
    }

    #[test]
    fn a_200_is_not_a_fence_even_though_it_is_success() {
        // The one claim this adapter must never make: that any 2xx other
        // than exactly 204 is a fence. The delivery profile attaches the
        // promise to that one status and nothing else.
        let (url, _headers) = one_shot_server(200);
        let adapter = RadisAdapter::without_auth();
        let target = Target::new(Provider::Radis, url);

        let attempt = attempt_via(&adapter, &intent(), &target);

        assert_eq!(
            attempt.assurance().provider_level(),
            Some(ProviderLevel::Requested)
        );
        assert!(!attempt.assurance().observed_afterwards());
    }

    #[test]
    fn a_503_is_recorded_as_a_failed_attempt_not_silently_dropped() {
        let (url, _headers) = one_shot_server(503);
        let adapter = RadisAdapter::without_auth();
        let target = Target::new(Provider::Radis, url);

        let attempt = attempt_via(&adapter, &intent(), &target);

        assert!(attempt.evidence.iter().any(
            |e| matches!(&e.kind, EvidenceKind::AttemptFailed { detail } if detail.contains("503"))
        ));
    }

    #[test]
    fn an_unreachable_target_is_recorded_as_a_failed_attempt() {
        // Nothing is listening on this port; ureq must see a connection
        // failure, and it must still come back as a recorded Attempt, not
        // an Err — see radis_evidence_core::Adapter's contract docs.
        let adapter = RadisAdapter::without_auth().with_timeout(StdDuration::from_millis(500));
        let target = Target::new(
            Provider::Radis,
            "http://127.0.0.1:1/.well-known/radis/invalidate",
        );

        let attempt = attempt_via(&adapter, &intent(), &target);

        assert_eq!(
            attempt.assurance().provider_level(),
            Some(ProviderLevel::Requested)
        );
        assert!(
            attempt
                .evidence
                .iter()
                .any(|e| matches!(&e.kind, EvidenceKind::AttemptFailed { .. }))
        );
    }

    #[test]
    fn a_misrouted_target_is_refused_before_any_network_call() {
        let adapter = RadisAdapter::without_auth();
        let target = Target::new(Provider::Cloudflare, "zone-123");

        let err = adapter.validate(&intent(), &target).unwrap_err();
        assert!(matches!(err, AdapterError::WrongTarget { .. }));
    }

    #[test]
    fn a_bearer_token_is_presented_when_configured() {
        let (url, headers) = one_shot_server(204);
        let adapter = RadisAdapter::with_token("s3cr3t");
        let target = Target::new(Provider::Radis, url);

        attempt_via(&adapter, &intent(), &target);

        let seen = headers.recv_timeout(StdDuration::from_secs(2)).unwrap();
        assert!(
            seen.iter()
                .any(|h| h.eq_ignore_ascii_case("authorization: bearer s3cr3t"))
        );
    }

    #[test]
    fn assurance_computed_after_the_attempt_matches_a_fresh_computation() {
        // The record must never be able to disagree with itself: an
        // Assurance snapshot taken from the returned Attempt's evidence
        // must equal one computed independently from the same evidence.
        let (url, _headers) = one_shot_server(204);
        let adapter = RadisAdapter::without_auth();
        let target = Target::new(Provider::Radis, url);

        let attempt = attempt_via(&adapter, &intent(), &target);
        let recomputed = Assurance::from_evidence(&attempt.evidence);
        assert_eq!(attempt.assurance(), recomputed);
    }
    #[test]
    fn direct_adapter_validation_rejects_mutated_empty_intent() {
        let mut intent = Intent::new(
            radis_evidence_core::Origin::parse("https://shop.example").unwrap(),
            vec!["g".into()],
        )
        .unwrap();
        intent.groups.clear();
        let target = Target::new(
            Provider::Radis,
            "http://127.0.0.1:1/.well-known/radis/invalidate",
        );
        assert!(matches!(
            RadisAdapter::without_auth().validate(&intent, &target),
            Err(AdapterError::InvalidIntent { .. })
        ));
    }
}
