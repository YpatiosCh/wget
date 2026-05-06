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
    about = "A fast, async HTTP downloader written in Rust",
    after_help = "\
EXAMPLES:
    wget https://example.com/file.zip
    wget -O output.zip https://example.com/file.zip
    wget -P ~/downloads -i urls.txt
    wget --mirror --convert-links https://example.com
    wget --rate-limit 500k --tries 5 https://example.com/big.iso",
    help_template = "\
{name} {version}
{about}

\x1b[1;4mUSAGE\x1b[0m
    {usage}

{all-args}
{after-help}
"
)]
pub struct Cli {
    /// URLs to download
    #[arg(value_name = "URL")]
    pub urls: Vec<Url>,

    /// Save output to FILE instead of the derived filename
    #[arg(short = 'O', long = "output-document", value_name = "FILE",
          help_heading = "Download")]
    pub output_document: Option<String>,

    /// Save files under DIR
    #[arg(short = 'P', long = "directory-prefix", value_name = "DIR",
          default_value = ".", help_heading = "Download")]
    pub directory_prefix: String,

    /// Throttle download speed (e.g. 500k, 2M)
    #[arg(long = "rate-limit", value_name = "RATE", help_heading = "Download")]
    pub rate_limit: Option<String>,

    /// Connection timeout in seconds
    #[arg(long = "timeout", value_name = "SECS", default_value_t = 30,
          help_heading = "Download")]
    pub timeout: u64,

    /// Retry attempts on transient failure
    #[arg(long = "tries", value_name = "N", default_value_t = 3,
          help_heading = "Download")]
    pub tries: u32,

    /// Read URLs from FILE, one per line (lines starting with # are ignored)
    #[arg(short = 'i', long = "input-file", value_name = "FILE",
          help_heading = "Input")]
    pub input_file: Option<PathBuf>,

    /// Suppress all progress and log output
    #[arg(short = 'q', long = "quiet", help_heading = "Output")]
    pub quiet: bool,

    /// Run in background and write log to 'wget-log'
    #[arg(short = 'B', long = "background", help_heading = "Output")]
    pub background: bool,

    /// Recursively crawl and save the entire site (same host only)
    #[arg(long = "mirror", help_heading = "Mirror")]
    pub mirror: bool,

    /// Rewrite saved links so the site works offline
    #[arg(long = "convert-links", help_heading = "Mirror")]
    pub convert_links: bool,

    /// Skip files with these extensions, comma-separated (e.g. gif,jpg)
    #[arg(short = 'R', long = "reject", value_name = "EXT,...",
          value_delimiter = ',', help_heading = "Mirror")]
    pub reject: Vec<String>,

    /// Skip these URL path prefixes during crawl
    #[arg(short = 'X', long = "exclude-directories", value_name = "DIR,...",
          value_delimiter = ',', help_heading = "Mirror")]
    pub exclude_directories: Vec<String>,
}

#[derive(Debug, Clone)]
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

        validate_structure(&cli)?;

        build_config(&cli)
    }
}

fn validate_structure(cli: &Cli) -> Result<(), WgetError> {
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

    Ok(())
}

fn build_config(cli: &Cli) -> Result<Config, WgetError> {
    let mut urls = cli.urls.clone();

    if let Some(file) = &cli.input_file {
        let file_urls = parse_urls_from_file(file)?;
        urls.extend(file_urls);
    }

    if urls.is_empty() {
        return Err(WgetError::ParseError("No URLs provided".into()));
    }

    if cli.mirror && urls.len() != 1 {
        return Err(WgetError::ParseError(
            "--mirror requires exactly one URL".into(),
        ));
    }

    let rate_limit = match &cli.rate_limit {
        Some(rate_str) => {
            let parsed = parse_rate(rate_str)?;
            if parsed == 0 {
                return Err(WgetError::ParseError(
                    "--rate-limit must be greater than 0".into(),
                ));
            }
            Some(parsed)
        }
        None => None,
    };

    let cfg = Config {
        urls,
        output_document: cli.output_document.clone(),
        directory_prefix: cli.directory_prefix.clone(),
        input_file: cli.input_file.clone(),
        background: cli.background,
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

pub fn parse_urls_from_file<P: AsRef<Path>>(path: P) -> Result<Vec<Url>, WgetError> {
    let file = File::open(&path).map_err(WgetError::Io)?;

    let reader = BufReader::new(file);
    let mut urls = Vec::new();

    for (line_number, line) in reader.lines().enumerate() {
        let line = line.map_err(WgetError::Io)?;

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
