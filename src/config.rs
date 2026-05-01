use clap::Parser;

use crate::error::WgetError;

#[derive(Parser, Debug)]
#[command(name = "wget", disable_help_flag = true, disable_version_flag = true)]
pub struct Cli {
    #[arg()]
    pub urls: Vec<String>,

    #[arg(short = 'O', long = "output-document")]
    pub output_document: Option<String>,

    #[arg(short = 'P', long = "directory-prefix", default_value = ".")]
    pub directory_prefix: String,

    #[arg(short = 'i', long = "input-file")]
    pub input_file: Option<String>,

    #[arg(short = 'B', long = "background")]
    pub background: bool,

    #[arg(short = 'R', long = "reject", value_delimiter = ',')]
    pub reject: Vec<String>,

    #[arg(short = 'X', long = "exclude-directories", value_delimiter = ',')]
    pub exclude_directories: Vec<String>,

    #[arg(long = "rate-limit")]
    pub rate_limit: Option<String>,

    #[arg(long = "mirror")]
    pub mirror: bool,

    #[arg(long = "convert-links")]
    pub convert_links: bool,

    #[arg(long = "timeout", default_value_t = 30)]
    pub timeout: u64,

    #[arg(long = "tries", default_value_t = 3)]
    pub tries: u32,

    #[arg(short = 'q', long = "quiet")]
    pub quiet: bool,

    #[arg(short = 'h', long = "help")]
    pub help: bool,

    #[arg(short = 'V', long = "version")]
    pub version: bool,
}

#[derive(Debug)]
#[allow(dead_code)] // fields wired up across later milestones
pub struct Config {
    pub urls: Vec<String>,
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
    pub show_help: bool,
    pub show_version: bool,
}

impl Config {
    pub fn from_args() -> Result<Self, WgetError> {
        let cli = Cli::parse();

        let rate_limit = match cli.rate_limit {
            Some(ref s) => Some(parse_rate(s)?),
            None => None,
        };

        let cfg = Self {
            urls: cli.urls,
            output_document: cli.output_document,
            directory_prefix: cli.directory_prefix,
            input_file: cli.input_file,
            background: cli.background,
            reject: cli.reject,
            exclude_directories: cli.exclude_directories,
            rate_limit,
            mirror: cli.mirror,
            convert_links: cli.convert_links,
            timeout: cli.timeout,
            tries: cli.tries,
            quiet: cli.quiet,
            show_help: cli.help,
            show_version: cli.version,
        };

        validate(&cfg)?;

        Ok(cfg)
    }
}

fn validate(cfg: &Config) -> Result<(), WgetError> {
    // -O + -i with multiple URLs is caught at runtime after reading the file.
    // -O + -i with exactly one URL is allowed.

    if !cfg.mirror
        && (!cfg.reject.is_empty() || !cfg.exclude_directories.is_empty() || cfg.convert_links)
    {
        return Err(WgetError::ParseError(
            "Flags -R, -X, --convert-links require --mirror".into(),
        ));
    }

    Ok(())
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

    fn base_config() -> Config {
        Config {
            urls: vec![],
            output_document: None,
            directory_prefix: ".".into(),
            input_file: None,
            background: false,
            reject: vec![],
            exclude_directories: vec![],
            rate_limit: None,
            mirror: false,
            convert_links: false,
            timeout: 30,
            tries: 3,
            quiet: false,
            show_help: false,
            show_version: false,
        }
    }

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

    // -------- validate --------

    #[test]
    fn validate_reject_without_mirror_errors() {
        let mut cfg = base_config();
        cfg.reject = vec!["gif".into()];
        assert!(validate(&cfg).is_err());
    }

    #[test]
    fn validate_exclude_dirs_without_mirror_errors() {
        let mut cfg = base_config();
        cfg.exclude_directories = vec!["/private".into()];
        assert!(validate(&cfg).is_err());
    }

    #[test]
    fn validate_convert_links_without_mirror_errors() {
        let mut cfg = base_config();
        cfg.convert_links = true;
        assert!(validate(&cfg).is_err());
    }

    #[test]
    fn validate_output_document_with_input_file_ok() {
        let mut cfg = base_config();
        cfg.output_document = Some("out.bin".into());
        cfg.input_file = Some("urls.txt".into());
        assert!(validate(&cfg).is_ok());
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
