#![cfg_attr(target_os = "none", no_std, no_main)]

#[cfg(any(test, target_os = "none"))]
mod boost;
#[cfg(any(test, target_os = "none"))]
mod catalogue;
#[cfg(target_os = "none")]
mod firmware;
#[cfg(target_os = "none")]
mod nand;
#[cfg(target_os = "none")]
mod watch;

#[cfg(target_os = "none")]
cmf_wp2_app::entry!(watch::run);

#[cfg(not(target_os = "none"))]
fn main() -> std::process::ExitCode {
    eprintln!("{}", fmc_reader::locale::HOST_NOTICE);
    std::process::ExitCode::FAILURE
}
