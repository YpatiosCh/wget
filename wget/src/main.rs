use wget_lib::config::Config;

fn main() {
    match Config::from_args() {
        Ok(config) => {
            println!("Configuration parsed successfully: {:#?}", config);
        }
        Err(e) => {
            eprintln!("Error parsing configuration: {}", e);
            std::process::exit(1);
        }
    }
}
