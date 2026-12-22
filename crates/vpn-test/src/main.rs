//! Signs in to a VPN gateway, prints what the gateway says is behind it, and
//! opens SSH to one host there. It needs no administrator rights.

#[cfg(windows)]
mod ssh;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    windows::main()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("Only the Windows version is written so far.");
    std::process::ExitCode::FAILURE
}
