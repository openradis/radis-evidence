//! Argument parsing for the `radis-evidence` binary.
//!
//! Hand-rolled rather than pulled from a crate, the same call this
//! workspace already made for `radis_evidence_core::id`'s identifiers: the
//! whole surface is four subcommands and a handful of flags, and a
//! durable-evidence project's own CLI is a bad place to widen the
//! dependency surface for something this small.

use std::path::PathBuf;

/// The parsed form of whatever the user typed after `radis-evidence`.
pub(crate) enum Command {
    /// `record`: dispatch through an adapter and durably record the
    /// resulting attempt.
    Record(RecordArgs),
    /// `observe`: append an independent afterwards-observation to an
    /// attempt already on file.
    Observe(ObserveArgs),
    /// `show`: print one attempt, its intent, and its full evidence
    /// chain.
    Show(ShowArgs),
    /// `recent`: print the last N attempts, newest first.
    Recent(RecentArgs),
    /// `-h` / `--help` / `help`, or no subcommand at all.
    Help,
}

/// Arguments to `record`.
pub(crate) struct RecordArgs {
    /// Path to the SQLite store.
    pub(crate) db: PathBuf,
    /// The intent's origin, e.g. `https://shop.example`.
    pub(crate) origin: String,
    /// One or more opaque group/tag identifiers naming what changed.
    pub(crate) groups: Vec<String>,
    /// Which delivery system to dispatch through. Only `"radis"` is
    /// implemented — see `adapters/radis-vendor` for why vendor CDNs are
    /// not wired up here.
    pub(crate) provider: String,
    /// The target's locator — for `radis`, the invalidation endpoint's
    /// full URL.
    pub(crate) locator: String,
    /// An optional bearer token to present to the target.
    pub(crate) token: Option<String>,
    /// An optional per-request timeout override, in milliseconds.
    pub(crate) timeout_ms: Option<u64>,
}

/// Arguments to `observe`.
pub(crate) struct ObserveArgs {
    /// Path to the SQLite store.
    pub(crate) db: PathBuf,
    /// The attempt to append this observation to.
    pub(crate) attempt_id: String,
    /// What was observed, in the caller's own terms.
    pub(crate) what: String,
    /// An optional short, structured detail.
    pub(crate) detail: Option<String>,
}

/// Arguments to `show`.
pub(crate) struct ShowArgs {
    /// Path to the SQLite store.
    pub(crate) db: PathBuf,
    /// The attempt to show.
    pub(crate) attempt_id: String,
}

/// Arguments to `recent`.
pub(crate) struct RecentArgs {
    /// Path to the SQLite store.
    pub(crate) db: PathBuf,
    /// How many attempts to print, newest first.
    pub(crate) limit: usize,
}

/// Why argument parsing failed — always a usage error, reported before
/// anything is dispatched or recorded.
pub(crate) struct ParseError(pub(crate) String);

/// Parse `argv` (excluding the program name) into a [`Command`].
///
/// # Errors
///
/// Returns [`ParseError`] with a human-readable description of what was
/// wrong or missing.
pub(crate) fn parse(mut argv: impl Iterator<Item = String>) -> Result<Command, ParseError> {
    let Some(subcommand) = argv.next() else {
        return Ok(Command::Help);
    };

    match subcommand.as_str() {
        "-h" | "--help" | "help" => Ok(Command::Help),
        "record" => parse_record(argv).map(Command::Record),
        "observe" => parse_observe(argv).map(Command::Observe),
        "show" => parse_show(argv).map(Command::Show),
        "recent" => parse_recent(argv).map(Command::Recent),
        other => Err(ParseError(format!(
            "unknown subcommand {other:?}; expected one of: record, observe, show, recent, help"
        ))),
    }
}

/// A minimal flag/positional scanner shared by every subcommand's parser:
/// walks `argv` once, handing each `--flag value` pair to `flag` and each
/// bare token to `positional`.
fn scan(
    argv: impl Iterator<Item = String>,
    mut flag: impl FnMut(&str, String) -> Result<(), ParseError>,
    mut positional: impl FnMut(String) -> Result<(), ParseError>,
) -> Result<(), ParseError> {
    let mut argv = argv.peekable();
    while let Some(token) = argv.next() {
        if let Some(name) = token.strip_prefix("--") {
            let value = argv
                .next()
                .ok_or_else(|| ParseError(format!("--{name} needs a value")))?;
            flag(name, value)?;
        } else {
            positional(token)?;
        }
    }
    Ok(())
}

fn required(field: &str, value: Option<String>) -> Result<String, ParseError> {
    value.ok_or_else(|| ParseError(format!("missing required --{field}")))
}

fn required_db(db: Option<PathBuf>) -> Result<PathBuf, ParseError> {
    db.ok_or_else(|| ParseError("missing required --db".to_string()))
}

fn parse_record(argv: impl Iterator<Item = String>) -> Result<RecordArgs, ParseError> {
    let (mut db, mut origin, mut provider, mut locator, mut token, mut timeout_ms) =
        (None, None, None, None, None, None);
    let mut groups = Vec::new();

    scan(
        argv,
        |name, value| {
            match name {
                "db" => db = Some(PathBuf::from(value)),
                "origin" => origin = Some(value),
                "group" => groups.push(value),
                "provider" => provider = Some(value),
                "locator" => locator = Some(value),
                "token" => token = Some(value),
                "timeout-ms" => {
                    timeout_ms = Some(value.parse().map_err(|_| {
                        ParseError(format!("--timeout-ms {value:?} is not a number"))
                    })?);
                }
                other => return Err(ParseError(format!("unknown flag --{other}"))),
            }
            Ok(())
        },
        |token| Err(ParseError(format!("unexpected argument {token:?}"))),
    )?;

    if groups.is_empty() {
        return Err(ParseError("at least one --group is required".to_string()));
    }

    Ok(RecordArgs {
        db: required_db(db)?,
        origin: required("origin", origin)?,
        groups,
        provider: required("provider", provider)?,
        locator: required("locator", locator)?,
        token,
        timeout_ms,
    })
}

fn parse_observe(argv: impl Iterator<Item = String>) -> Result<ObserveArgs, ParseError> {
    let (mut db, mut attempt_id, mut what, mut detail) = (None, None, None, None);

    scan(
        argv,
        |name, value| {
            match name {
                "db" => db = Some(PathBuf::from(value)),
                "what" => what = Some(value),
                "detail" => detail = Some(value),
                other => return Err(ParseError(format!("unknown flag --{other}"))),
            }
            Ok(())
        },
        |token| {
            if attempt_id.is_some() {
                return Err(ParseError(format!("unexpected argument {token:?}")));
            }
            attempt_id = Some(token);
            Ok(())
        },
    )?;

    Ok(ObserveArgs {
        db: required_db(db)?,
        attempt_id: attempt_id
            .ok_or_else(|| ParseError("missing required attempt id argument".to_string()))?,
        what: required("what", what)?,
        detail,
    })
}

fn parse_show(argv: impl Iterator<Item = String>) -> Result<ShowArgs, ParseError> {
    let (mut db, mut attempt_id) = (None, None);

    scan(
        argv,
        |name, value| {
            match name {
                "db" => db = Some(PathBuf::from(value)),
                other => return Err(ParseError(format!("unknown flag --{other}"))),
            }
            Ok(())
        },
        |token| {
            if attempt_id.is_some() {
                return Err(ParseError(format!("unexpected argument {token:?}")));
            }
            attempt_id = Some(token);
            Ok(())
        },
    )?;

    Ok(ShowArgs {
        db: required_db(db)?,
        attempt_id: attempt_id
            .ok_or_else(|| ParseError("missing required attempt id argument".to_string()))?,
    })
}

fn parse_recent(argv: impl Iterator<Item = String>) -> Result<RecentArgs, ParseError> {
    let (mut db, mut limit) = (None, 20usize);

    scan(
        argv,
        |name, value| {
            match name {
                "db" => db = Some(PathBuf::from(value)),
                "limit" => {
                    limit = value
                        .parse()
                        .map_err(|_| ParseError(format!("--limit {value:?} is not a number")))?;
                }
                other => return Err(ParseError(format!("unknown flag --{other}"))),
            }
            Ok(())
        },
        |token| Err(ParseError(format!("unexpected argument {token:?}"))),
    )?;

    Ok(RecentArgs {
        db: required_db(db)?,
        limit,
    })
}

/// The top-level usage text `help` (and a parse error) prints.
pub(crate) const USAGE: &str = "\
radis-evidence — record and inspect honest evidence about delivery infrastructure.

USAGE:
    radis-evidence <SUBCOMMAND> [OPTIONS]

SUBCOMMANDS:
    record --db PATH --origin URL --group NAME [--group NAME ...]
           --provider radis --locator URL [--token TOKEN] [--timeout-ms N]
        Dispatch through an adapter and durably record the resulting attempt.

    observe --db PATH ATTEMPT_ID --what TEXT [--detail TEXT]
        Append an independent afterwards-observation to an attempt on file.

    show --db PATH ATTEMPT_ID
        Print one attempt, its intent, and its full evidence chain, with the
        computed assurance and exactly which evidence produced it.

    recent --db PATH [--limit N]
        Print the last N attempts (default 20), newest first.

All output is JSON on stdout. Errors are printed to stderr; the process
exits non-zero on any failure.
";
