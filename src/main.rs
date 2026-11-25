fn main() {
    if let Err(err) = catchword::cli::run() {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}
