use clap::Parser;

fn main() {
    let args = boxers::cli::Cli::parse();
    match args.execute() {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            let reason = format!("{error:#}").escape_debug().to_string();
            if args.json {
                eprintln!("{}", serde_json::json!({"error": reason}));
            } else {
                eprintln!("boxers: {reason}");
            }
            std::process::exit(1);
        }
    }
}
