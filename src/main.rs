mod backup;
mod cli;
mod compare;
mod discovery;
mod output;
mod save;

fn main() {
    if let Err(error) = cli::run() {
        eprintln!("error: {}", output::terminal(&format!("{error:#}")));
        std::process::exit(1);
    }
}
