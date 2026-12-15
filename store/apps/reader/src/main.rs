#![cfg_attr(target_os = "none", no_std, no_main)]

#[cfg(target_os = "none")]
fmc_reader::entry!(fmc_reader::run);

#[cfg(not(target_os = "none"))]
fn main() {}
