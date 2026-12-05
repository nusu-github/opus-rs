//! Pure-Rust, zero-dependency `getopt_long`-compatible CLI argument parser for `opusenc` and `opusdec`.
//!
//! Handles short options (`-h`, `-V`), long options (`--opt`, `--opt=val`, `--opt val`),
//! end-of-options marker (`--`), and bare `-` as a positional stdin/stdout argument.

use core::fmt;

/// Specification of a single CLI option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptSpec {
    /// Long option name without leading `--` (e.g. `"bitrate"`).
    pub long: &'static str,
    /// Optional single-character short flag (e.g. `Some('h')`).
    pub short: Option<char>,
    /// Whether this option requires a value argument.
    pub takes_arg: bool,
}

/// One parsed CLI item in command-line order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedItem {
    /// Recognized option `(long_name, optional_value)`.
    Option {
        long: &'static str,
        value: Option<String>,
    },
    /// Positional argument (including bare `"-"`).
    Positional(String),
}

/// CLI argument parsing error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgError {
    UnknownOption(String),
    MissingArg(String),
    UnexpectedArg(String),
}

impl fmt::Display for ArgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownOption(opt) => write!(f, "unrecognized option '{opt}'"),
            Self::MissingArg(opt) => write!(f, "option '{opt}' requires an argument"),
            Self::UnexpectedArg(opt) => write!(f, "option '{opt}' does not allow an argument"),
        }
    }
}

impl std::error::Error for ArgError {}

/// Parses CLI arguments (excluding `argv[0]`) according to `specs`.
///
/// Mirrors GNU `getopt_long` permutation behavior: options and positional arguments
/// may appear in any order before `--`; everything after `--` is positional; bare `"-"`
/// is always treated as a positional argument (stdin/stdout).
pub fn parse_args<I, S>(args: I, specs: &[OptSpec]) -> Result<Vec<ParsedItem>, ArgError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let raw: Vec<String> = args.into_iter().map(Into::into).collect();
    let mut items = Vec::with_capacity(raw.len());
    let mut i = 0usize;
    let mut positional_only = false;

    while i < raw.len() {
        let arg = &raw[i];
        i += 1;

        if positional_only || arg == "-" || !arg.starts_with('-') {
            items.push(ParsedItem::Positional(arg.clone()));
            continue;
        }

        if arg == "--" {
            positional_only = true;
            continue;
        }

        if let Some(rest) = arg.strip_prefix("--") {
            let (name, inline_val) = match rest.find('=') {
                Some(eq_pos) => (&rest[..eq_pos], Some(&rest[eq_pos + 1..])),
                None => (rest, None),
            };

            let spec = find_long_option(specs, name)
                .ok_or_else(|| ArgError::UnknownOption(format!("--{name}")))?;

            if spec.takes_arg {
                let val = if let Some(v) = inline_val {
                    v.to_string()
                } else if i < raw.len() {
                    let v = raw[i].clone();
                    i += 1;
                    v
                } else {
                    return Err(ArgError::MissingArg(format!("--{}", spec.long)));
                };
                items.push(ParsedItem::Option {
                    long: spec.long,
                    value: Some(val),
                });
            } else {
                if inline_val.is_some() {
                    return Err(ArgError::UnexpectedArg(format!("--{}", spec.long)));
                }
                items.push(ParsedItem::Option {
                    long: spec.long,
                    value: None,
                });
            }
            continue;
        }

        // Short flag cluster (e.g. "-h", "-V")
        let short_chars = &arg[1..];
        for (byte_idx, ch) in short_chars.char_indices() {
            let spec = specs
                .iter()
                .find(|s| s.short == Some(ch))
                .ok_or_else(|| ArgError::UnknownOption(format!("-{ch}")))?;

            if spec.takes_arg {
                let rem_start = byte_idx + ch.len_utf8();
                let val = if rem_start < short_chars.len() {
                    short_chars[rem_start..].to_string()
                } else if i < raw.len() {
                    let v = raw[i].clone();
                    i += 1;
                    v
                } else {
                    return Err(ArgError::MissingArg(format!("-{ch}")));
                };
                items.push(ParsedItem::Option {
                    long: spec.long,
                    value: Some(val),
                });
                break;
            } else {
                items.push(ParsedItem::Option {
                    long: spec.long,
                    value: None,
                });
            }
        }
    }

    Ok(items)
}

fn find_long_option<'a>(specs: &'a [OptSpec], name: &str) -> Option<&'a OptSpec> {
    if let Some(exact) = specs.iter().find(|s| s.long == name) {
        return Some(exact);
    }
    None
}

/// Converts raw OS CLI arguments (excluding `argv[0]`) to UTF-8 `String`s without panicking.
///
/// Returns an `Err` message if any argument contains non-UTF-8 bytes so binaries can exit
/// cleanly with status code `1` instead of panicking with `101`.
pub fn collect_utf8_os_args<I>(args: I) -> Result<Vec<String>, String>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    let mut out = Vec::new();
    for arg in args {
        match arg.into_string() {
            Ok(s) => out.push(s),
            Err(_) => return Err("Error: CLI argument is not valid UTF-8".to_string()),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_SPECS: &[OptSpec] = &[
        OptSpec {
            long: "help",
            short: Some('h'),
            takes_arg: false,
        },
        OptSpec {
            long: "version",
            short: Some('V'),
            takes_arg: false,
        },
        OptSpec {
            long: "bitrate",
            short: None,
            takes_arg: true,
        },
        OptSpec {
            long: "quiet",
            short: None,
            takes_arg: false,
        },
    ];

    #[test]
    fn parses_mixed_options_dash_and_separator() {
        let parsed = parse_args(
            ["--quiet", "--bitrate=96", "-", "--", "--not-a-flag"],
            TEST_SPECS,
        )
        .expect("parse");
        assert_eq!(
            parsed,
            vec![
                ParsedItem::Option {
                    long: "quiet",
                    value: None
                },
                ParsedItem::Option {
                    long: "bitrate",
                    value: Some("96".to_string())
                },
                ParsedItem::Positional("-".to_string()),
                ParsedItem::Positional("--not-a-flag".to_string()),
            ]
        );
    }

    #[test]
    fn rejects_unknown_and_missing_arg() {
        assert!(matches!(
            parse_args(["--unknown"], TEST_SPECS),
            Err(ArgError::UnknownOption(_))
        ));
        assert!(matches!(
            parse_args(["--bitrate"], TEST_SPECS),
            Err(ArgError::MissingArg(_))
        ));
        assert!(matches!(
            parse_args(["--quiet=1"], TEST_SPECS),
            Err(ArgError::UnexpectedArg(_))
        ));
    }
}
