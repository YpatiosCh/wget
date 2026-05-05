mod config;
mod consts;
mod downloader;
mod error;
mod filename;
mod logger;
mod mirror;
mod progress;
mod rate_limiter;
mod scanner;

use std::sync::Arc;

use config::Config;
use consts::MAX_INPUT_FILE_CONCURRENCY;
use error::WgetError;
use logger::Logger;
use tokio::sync::Semaphore;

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

    let log = Logger::from_config(&config)?;

    // Single-file download path: exactly one URL, no -i, no --mirror.
    if config.urls.len() == 1 && config.input_file.is_none() && !config.mirror {
        let url = config.urls[0].clone();
        return rt.block_on(downloader::download(&url, &config, log));
    }

    // Multi-file download path: spawn one task per URL, bounded by semaphore.
    if !config.mirror {
        let urls = config.urls.clone();
        let sem = Arc::new(Semaphore::new(MAX_INPUT_FILE_CONCURRENCY));
        return rt.block_on(async {
            let handles: Vec<_> = urls
                .into_iter()
                .map(|url| {
                    let cfg = config.clone();
                    let log = log.clone();
                    let sem = Arc::clone(&sem);
                    tokio::spawn(async move {
                        let _permit = sem.acquire_owned().await.unwrap();
                        downloader::download(&url, &cfg, log).await
                    })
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

    Ok(())
    // Mirror mode: recursive same-host crawl from a single start URL validated in config build

    // let start = config.urls[0].clone();
    // rt.block_on(mirror::mirror(&start, &config))
}
