use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::path::PathBuf;

use clap::Parser;
use url::Url;

use crate::error::WgetError;

#[derive(Parser, Debug)]
#[command(
    name = "wget",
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
    pub input_file: Option<PathBuf>,

    /// Run download in background mode
    #[arg(short = 'B', long = "background")]
    pub background: bool,

    /// File extensions to reject (comma-separated)
    #[arg(short = 'R', long = "reject", value_delimiter = ',')]
    pub reject: Vec<String>,

    /// Directories to exclude when mirroring (comma-separated)
    #[arg(short = 'X', long = "exclude-directories", value_delimiter = ',')]
    pub exclude_directories: Vec<String>,

    /// Limit download rate (e.g. 500k, 2M)
    #[arg(long = "rate-limit")]
    pub rate_limit: Option<String>,

    /// Enable mirror mode (recursive download)
    #[arg(long = "mirror")]
    pub mirror: bool,

    /// Convert links for offline browsing
    #[arg(long = "convert-links")]
    pub convert_links: bool,

    /// Request timeout in seconds
    #[arg(long = "timeout", default_value_t = 30)]
    pub timeout: u64,

    /// Number of retry attempts
    #[arg(long = "tries", default_value_t = 3)]
    pub tries: u32,

    /// Quiet mode (minimal output)
    #[arg(short = 'q', long = "quiet")]
    pub quiet: bool,
}

#[derive(Debug)]
#[allow(dead_code)] // fields wired up across later milestones
pub struct Config {
    pub urls: Vec<Url>,
    pub output_document: Option<String>,
    pub directory_prefix: String,
    pub input_file: Option<PathBuf>,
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

        validate(&cli)?;

        transform_cli_to_config(&cli)
    }
}

fn validate(cli: &Cli) -> Result<(), WgetError> {
    // Input
    if cli.urls.is_empty() && cli.input_file.is_none() {
        return Err(WgetError::ParseError(
            "No input provided: specify at least one URL or --input-file".into(),
        ));
    }

    // Conflicts
    if cli.background && cli.quiet {
        return Err(WgetError::ParseError(
            "--background cannot be used with --quiet".into(),
        ));
    }

    // Mirror dependencies
    if !cli.mirror {
        if !cli.reject.is_empty() {
            return Err(WgetError::ParseError(
                "-R/--reject requires --mirror".into(),
            ));
        }

        if !cli.exclude_directories.is_empty() {
            return Err(WgetError::ParseError(
                "-X/--exclude-directories requires --mirror".into(),
            ));
        }

        if cli.convert_links {
            return Err(WgetError::ParseError(
                "--convert-links requires --mirror".into(),
            ));
        }
    }

    // Mirror constraints
    if cli.mirror && cli.output_document.is_some() {
        return Err(WgetError::ParseError(
            "--mirror cannot be used with -O/--output-document".into(),
        ));
    }

    // Numeric constraints
    if cli.timeout == 0 {
        return Err(WgetError::ParseError(
            "--timeout must be greater than 0".into(),
        ));
    }

    if cli.tries == 0 {
        return Err(WgetError::ParseError(
            "--tries must be greater than 0".into(),
        ));
    }

    // Rate limit
    if let Some(rate) = &cli.rate_limit {
        let parsed = parse_rate(rate)?;

        if parsed == 0 {
            return Err(WgetError::ParseError(
                "--rate-limit must be greater than 0".into(),
            ));
        }
    }

    Ok(())
}

fn transform_cli_to_config(cli: &Cli) -> Result<Config, WgetError> {
    let mut urls = cli.urls.clone();

    if let Some(file) = &cli.input_file {
        let file_urls = load_urls_from_file(file)?;
        urls.extend(file_urls);
    }

    if urls.is_empty() {
        return Err(WgetError::ParseError("No URLs provided".into()));
    }

    let rate_limit = match &cli.rate_limit {
        Some(rate_str) => Some(parse_rate(rate_str)?),
        None => None,
    };

    let cfg = Config {
        urls: urls,
        output_document: cli.output_document.clone(),
        directory_prefix: cli.directory_prefix.clone(),
        input_file: cli.input_file.clone(),
        background: cli.background.clone(),
        reject: cli.reject.clone(),
        exclude_directories: cli.exclude_directories.clone(),
        rate_limit,
        mirror: cli.mirror,
        convert_links: cli.convert_links,
        timeout: cli.timeout,
        tries: cli.tries,
        quiet: cli.quiet,
    };

    Ok(cfg)
}

fn parse_rate(input: &str) -> Result<u64, WgetError> {
    let input = input.trim();

    let (num, multiplier) = match input.chars().last() {
        Some('k') | Some('K') => (&input[..input.len() - 1], 1_000),
        Some('m') | Some('M') => (&input[..input.len() - 1], 1_000_000),
        Some(c) if c.is_ascii_digit() => (input, 1),
        _ => return Err(WgetError::ParseError("Invalid rate suffix".into())),
    };

    let number: u64 = num
        .trim()
        .parse()
        .map_err(|_| WgetError::ParseError("Invalid rate number".into()))?;

    Ok(number * multiplier)
}

pub fn load_urls_from_file<P: AsRef<Path>>(path: P) -> Result<Vec<Url>, WgetError> {
    let file = File::open(&path).map_err(|e| {
        WgetError::ParseError(format!(
            "Failed to open input file '{}': {}",
            path.as_ref().display(),
            e
        ))
    })?;

    let reader = BufReader::new(file);
    let mut urls = Vec::new();

    for (line_number, line) in reader.lines().enumerate() {
        let line = line.map_err(|e| {
            WgetError::ParseError(format!(
                "Error reading file '{}', line {}: {}",
                path.as_ref().display(),
                line_number + 1,
                e
            ))
        })?;

        let trimmed = line.trim();

        // Skip empty lines
        if trimmed.is_empty() {
            continue;
        }

        // Skip comments (wget-style)
        if trimmed.starts_with('#') {
            continue;
        }

        // Parse URL
        let url = Url::parse(trimmed).map_err(|e| {
            WgetError::ParseError(format!(
                "Invalid URL in file '{}', line {}: '{}' ({})",
                path.as_ref().display(),
                line_number + 1,
                trimmed,
                e
            ))
        })?;

        urls.push(url);
    }

    if urls.is_empty() {
        return Err(WgetError::ParseError(format!(
            "No valid URLs found in file '{}'",
            path.as_ref().display()
        )));
    }

    Ok(urls)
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
