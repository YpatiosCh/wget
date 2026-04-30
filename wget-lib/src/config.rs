use clap::Parser;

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
    pub fn from_args() -> Result<Self, String> {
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

fn validate(cfg: &Config) -> Result<(), String> {
    if cfg.output_document.is_some() && cfg.input_file.is_some() {
        return Err("Cannot use -O with -i".into());
    }

    if !cfg.mirror
        && (!cfg.reject.is_empty() || !cfg.exclude_directories.is_empty() || cfg.convert_links)
    {
        return Err("Flags -R, -X, --convert-links require --mirror".into());
    }

    Ok(())
}

fn parse_rate(input: &str) -> Result<u64, String> {
    let last = input.chars().last().ok_or("Invalid rate")?;

    let number_part = input.trim_end_matches(|c: char| c.is_ascii_alphabetic());

    let number: u64 = number_part.parse().map_err(|_| "Invalid rate number")?;

    match last {
        'k' | 'K' => Ok(number * 1000),
        'm' | 'M' => Ok(number * 1_000_000),
        _ if last.is_ascii_digit() => Ok(number),
        _ => Err("Invalid rate suffix".into()),
    }
}
