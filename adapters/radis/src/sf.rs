//! Minimal RFC 8941 Structured-Fields `sf-string` encoding for exactly the
//! two header values this adapter sends.
//!
//! This is deliberately not a general Structured Fields implementation —
//! `radis-http` in the RADIS monorepo is that, and this crate has no
//! access to it and no business duplicating it wholesale. What is here is
//! the minimum needed to encode values this adapter itself controls
//! (`intent.groups`, `intent.origin`) into valid `sf-string` and
//! `sf-list-of-strings` wire syntax, with validation that rejects
//! anything the grammar cannot represent rather than emitting malformed
//! bytes.

use radis_evidence_core::AdapterError;

/// Encode one value as an RFC 8941 `sf-string`: a double-quoted string
/// with `\` and `"` backslash-escaped, restricted to the grammar's
/// allowed range (`%x20-21 / %x23-5B / %x5D-7E`, plus the two escape
/// sequences) — visible ASCII and space, excluding an unescaped `"` or
/// `\`.
///
/// # Errors
///
/// Returns [`AdapterError::InvalidIntent`] if `value` contains a byte
/// outside that range (a control character, for instance) — this adapter
/// refuses to send bytes it cannot faithfully represent rather than
/// silently truncating or replacing them.
pub fn sf_string(value: &str) -> Result<String, AdapterError> {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for b in value.bytes() {
        match b {
            b'"' | b'\\' => {
                out.push('\\');
                out.push(b as char);
            }
            0x20..=0x7e => out.push(b as char),
            _ => {
                return Err(AdapterError::InvalidIntent {
                    reason: format!(
                        "group or origin value {value:?} contains a byte (0x{b:02x}) outside \
                         the sf-string grammar (visible ASCII and space only)"
                    ),
                });
            }
        }
    }
    out.push('"');
    Ok(out)
}

/// Encode `groups` as an RFC 8941 `sf-list` of `sf-string` members,
/// comma-space separated — the shape RADIS's `Cache-Group-Invalidation`
/// field requires.
///
/// # Errors
///
/// Returns [`AdapterError::InvalidIntent`] if any member cannot be
/// encoded as an `sf-string`; see [`sf_string`].
pub fn cache_group_invalidation_value(groups: &[String]) -> Result<String, AdapterError> {
    let mut out = String::new();
    for (i, g) in groups.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&sf_string(g)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_value_is_wrapped_in_quotes() {
        assert_eq!(sf_string("product:42").unwrap(), "\"product:42\"");
    }

    #[test]
    fn a_quote_and_backslash_are_escaped() {
        assert_eq!(sf_string("a\"b\\c").unwrap(), "\"a\\\"b\\\\c\"");
    }

    #[test]
    fn a_control_character_is_rejected() {
        assert!(sf_string("product:42\n").is_err());
    }

    #[test]
    fn groups_are_joined_as_a_comma_space_separated_list() {
        let groups = vec!["product:42".to_string(), "price-list:eu".to_string()];
        assert_eq!(
            cache_group_invalidation_value(&groups).unwrap(),
            "\"product:42\", \"price-list:eu\""
        );
    }

    #[test]
    fn a_single_group_has_no_separator() {
        let groups = vec!["product:42".to_string()];
        assert_eq!(
            cache_group_invalidation_value(&groups).unwrap(),
            "\"product:42\""
        );
    }
}
