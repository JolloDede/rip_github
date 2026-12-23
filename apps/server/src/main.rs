use std::process::ExitCode;

fn main() -> ExitCode {
    dotenv::dotenv().ok();

    server::main()
}
