mod config;
mod downloader;
mod error;

use config::Config;
use error::WgetError;

fn main() {
    if let Err(e) = run() {
        match &e {
            WgetError::HttpStatus(code, reason) => {
                eprintln!("error: status {code} {reason}");
            }
            other => eprintln!("error: {other}"),
        }
        std::process::exit(1);
    }
}

fn run() -> Result<(), WgetError> {
    let config = Config::from_args()?;

    // Single-file download path: exactly one URL, no -i, no --mirror.
    if config.urls.len() == 1 && config.input_file.is_none() && !config.mirror {
        let url = config.urls[0].clone();
        return tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(WgetError::Io)?
            .block_on(downloader::download(&url, &config));
    }

    // Other modes land in later milestones.
    println!("not yet implemented");
    Ok(())
}
