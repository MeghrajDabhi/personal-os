# Personal OS BR2_EXTERNAL makefile.
#
# Personal OS does not add Buildroot packages for its Rust services: the
# services are cross-compiled for x86_64-unknown-linux-musl by CI and installed
# into the target root filesystem by board/personalos/post-build.sh. This keeps
# the Buildroot build short and keeps the Rust build reproducible and testable
# outside Buildroot.
#
# If a future module needs to be built *inside* Buildroot, add the package
# directory under package/ and source it from Config.in.
