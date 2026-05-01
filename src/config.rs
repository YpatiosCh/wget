use clap::{ArgGroup, Parser};
use url::Url;

use crate::error::WgetError;

#[derive(Parser, Debug)]
#[command(name = "wget",  group(
        ArgGroup::new("input")
            .required(true)
            .args(&["urls", "input_file"])
    ),
    version,
    about = "A wget-like HTTP downloader written in Rust",
    long_about = "Supports downloading files, mirroring websites, rate limiting, and streaming output.",
    help_template = "\
{name} {version}
{about}

USAGE:
    {usage}

ARGS:
    {positionals}

OPTIONS:
    {options}
"
)]
pub struct Cli {
    /// URLs to download
    #[arg()]
    pub urls: Vec<Url>,

    /// Output file name (e.g. hello.jpeg)
    #[arg(short = 'O', long = "output-document")]
    pub output_document: Option<String>,

    /// Directory prefix where files are saved
    #[arg(short = 'P', long = "directory-prefix", default_value = ".")]
    pub directory_prefix: String,

    /// File containing URLs (one per line)
    #[arg(short = 'i', long = "input-file")]
    pub input_file: Option<String>,

    /// Run download in background mode
    #[arg(short = 'B', long = "background", conflicts_with = "quiet")]
    pub background: bool,

    /// File extensions to reject (comma-separated)
    #[arg(
        short = 'R',
        long = "reject",
        value_delimiter = ',',
        requires = "mirror"
    )]
    pub reject: Vec<String>,

    /// Directories to exclude when mirroring (comma-separated)
    #[arg(
        short = 'X',
        long = "exclude-directories",
        value_delimiter = ',',
        requires = "mirror"
    )]
    pub exclude_directories: Vec<String>,

    /// Limit download rate (e.g. 500k, 2M)
    #[arg(long = "rate-limit", value_parser = parse_rate)]
    pub rate_limit: Option<u64>,

    /// Enable mirror mode (recursive download)
    #[arg(long = "mirror")]
    pub mirror: bool,

    /// Convert links for offline browsing
    #[arg(long = "convert-links", requires = "mirror")]
    pub convert_links: bool,

    /// Request timeout in seconds
    #[arg(long = "timeout", default_value_t = 30)]
    pub timeout: u64,

    /// Number of retry attempts
    #[arg(long = "tries", default_value_t = 3)]
    pub tries: u32,

    /// Quiet mode (minimal output)
    #[arg(short = 'q', long = "quiet", conflicts_with = "background")]
    pub quiet: bool,
}

#[derive(Debug)]
#[allow(dead_code)] // fields wired up across later milestones
pub struct Config {
    pub urls: Vec<Url>,
    pub output_document: Option<String>,
    pub directory_prefix: String,
    pub input_file: Option<String>,
    pub background: bool,
    pub reject: Vec<String>,
    pub exclude_directories: Vec<String>,
    pub rate_limit: Option<u64>,
    pub mirror: bool,
    pub convert_links: bool,
    pub timeout: u64,
    pub tries: u32,
    pub quiet: bool,
}

impl Config {
    pub fn from_args() -> Result<Self, WgetError> {
        let cli = Cli::parse();

        let cfg = Self {
            urls: cli.urls,
            output_document: cli.output_document,
            directory_prefix: cli.directory_prefix,
            input_file: cli.input_file,
            background: cli.background,
            reject: cli.reject,
            exclude_directories: cli.exclude_directories,
            rate_limit: cli.rate_limit,
            mirror: cli.mirror,
            convert_links: cli.convert_links,
            timeout: cli.timeout,
            tries: cli.tries,
            quiet: cli.quiet,
        };

        Ok(cfg)
    }
}

fn parse_rate(input: &str) -> Result<u64, WgetError> {
    let last = input
        .chars()
        .last()
        .ok_or_else(|| WgetError::ParseError("Invalid rate".into()))?;

    let number_part = input.trim_end_matches(|c: char| c.is_ascii_alphabetic());

    let number: u64 = number_part
        .parse()
        .map_err(|_| WgetError::ParseError("Invalid rate number".into()))?;

    match last {
        'k' | 'K' => Ok(number * 1000),
        'm' | 'M' => Ok(number * 1_000_000),
        _ if last.is_ascii_digit() => Ok(number),
        _ => Err(WgetError::ParseError("Invalid rate suffix".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    // -------- parse_rate --------

    #[test]
    fn parse_rate_lower_k() {
        assert_eq!(parse_rate("300k").unwrap(), 300_000);
    }

    #[test]
    fn parse_rate_upper_m() {
        assert_eq!(parse_rate("2M").unwrap(), 2_000_000);
    }

    #[test]
    fn parse_rate_plain_number() {
        assert_eq!(parse_rate("1024").unwrap(), 1024);
    }

    #[test]
    fn parse_rate_upper_k() {
        assert_eq!(parse_rate("300K").unwrap(), 300_000);
    }

    #[test]
    fn parse_rate_lower_m() {
        assert_eq!(parse_rate("2m").unwrap(), 2_000_000);
    }

    #[test]
    fn parse_rate_empty_is_err() {
        assert!(parse_rate("").is_err());
    }

    #[test]
    fn parse_rate_bad_suffix_is_err() {
        assert!(parse_rate("100x").is_err());
    }

    // -------- CLI parsing via try_parse_from --------

    #[test]
    fn cli_unknown_flag_errors() {
        let res = Cli::try_parse_from(["wget", "--unknown-flag"]);
        assert!(res.is_err());
    }

    #[test]
    fn cli_reject_comma_separated() {
        let cli = Cli::try_parse_from(["wget", "-R=gif,jpg"]).unwrap();
        assert_eq!(cli.reject, vec!["gif".to_string(), "jpg".to_string()]);
    }

    #[test]
    fn cli_background_short_flag() {
        let cli = Cli::try_parse_from(["wget", "-B"]).unwrap();
        assert!(cli.background);
    }

    #[test]
    fn cli_timeout_long_with_eq() {
        let cli = Cli::try_parse_from(["wget", "--timeout=10"]).unwrap();
        assert_eq!(cli.timeout, 10);
    }
}
