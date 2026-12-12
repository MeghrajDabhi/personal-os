//! NOVA Floating Taskbar.
//!
//! Started by `nova-shell` as a separate process; it speaks the NOVA extension
//! ABI over the socket named in `NOVA_SOCKET`.

fn main() {
    if let Err(error) = nova_ext_sdk::run(Box::new(floating_taskbar::Taskbar::new())) {
        eprintln!("floating-taskbar: {error}");
        std::process::exit(1);
    }
}