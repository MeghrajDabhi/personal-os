# Personal OS shell profile.
#
# Keep this file POSIX-compatible: it is read by bash and, later, by the
# graphical session's environment import.

if [ -d /usr/local/bin ]; then
    PATH="/usr/local/bin:$PATH"
fi
export PATH

# Show the boot mode once per login. `personal status` has the full picture.
if [ -r /run/personalos/boot.json ] && [ -z "${PERSONALOS_BOOT_SHOWN:-}" ]; then
    PERSONALOS_BOOT_SHOWN=1
    export PERSONALOS_BOOT_SHOWN
fi

alias psx='personal'
