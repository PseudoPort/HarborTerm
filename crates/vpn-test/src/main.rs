//! Signs in to a VPN gateway, prints what the gateway says is behind it, and
//! opens SSH to one host there. It needs no administrator rights.

mod program;
mod ssh;

fn main() -> std::process::ExitCode {
    program::main()
}
