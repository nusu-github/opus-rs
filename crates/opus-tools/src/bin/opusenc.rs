#![forbid(unsafe_code)]

fn main() {
    let args = match opus_tools::cli_args::collect_utf8_os_args(std::env::args_os().skip(1)) {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(1);
        }
    };
    let code = opus_tools::enc::run(args);
    std::process::exit(code);
}
