#![cfg_attr(target_os = "none", no_std, no_main)]

#[cfg(target_os = "none")]
fmc_reader::entry!(fmc_reader::run);

#[cfg(not(target_os = "none"))]
fn main() -> std::process::ExitCode {
    eprintln!("{}", fmc_reader::locale::HOST_NOTICE);
    std::process::ExitCode::FAILURE
}
