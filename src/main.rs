mod config;
mod downloader;
mod error;
mod filename;
mod progress;
mod rate_limiter;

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

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(WgetError::Io)?;

    // Single-file download path: exactly one URL, no -i, no --mirror.
    if config.urls.len() == 1 && config.input_file.is_none() && !config.mirror {
        let url = config.urls[0].clone();
        return rt.block_on(downloader::download(&url, &config));
    }

    // Multi-file download path: spawn one task per URL, run concurrently.
    if !config.mirror {
        let urls = config.urls.clone();
        return rt.block_on(async {
            let handles: Vec<_> = urls
                .into_iter()
                .map(|url| {
                    let cfg = config.clone();
                    tokio::spawn(async move { downloader::download(&url, &cfg).await })
                })
                .collect();

            let mut first_err: Option<WgetError> = None;
            for handle in handles {
                match handle.await {
                    Ok(Err(e)) if first_err.is_none() => first_err = Some(e),
                    Err(e) if first_err.is_none() => {
                        first_err = Some(WgetError::Io(std::io::Error::other(e.to_string())));
                    }
                    _ => {}
                }
            }
            first_err.map_or(Ok(()), Err)
        });
    }

    // Mirror mode lands in a later milestone.
    println!("{:#?}", config);
    Ok(())
}
