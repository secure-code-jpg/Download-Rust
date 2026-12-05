#!/bin/sh
set -eu
. "$(dirname "$0")/gpu-policy.sh"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/sys" "$root/dev"
add_gpu() {
    mkdir -p "$root/pci/$2" "$root/sys/$1"
    printf '%s\n' "$3" > "$root/pci/$2/vendor"
    ln -s "$root/pci/$2" "$root/sys/$1/device"
    ln -s /dev/null "$root/dev/$1"
}
reject() {
    if configure_gpu "$root/sys" "$root/dev"; then
        printf '%s\n' 'Unexpected GPU acceptance' >&2
        exit 1
    fi
    [ -z "${DRI_PRIME+x}" ]
    [ -z "${MESA_LOADER_DRIVER_OVERRIDE+x}" ]
    [ -z "${LIBGL_ALWAYS_SOFTWARE+x}" ]
    [ -z "${GALLIUM_DRIVER+x}" ]
}
intel() {
    configure_gpu "$root/sys" "$root/dev"
    [ "$DRI_PRIME" = pci-0000_00_02_0 ]
    [ "$MESA_LOADER_DRIVER_OVERRIDE" = iris ]
    [ -z "${LIBGL_ALWAYS_SOFTWARE+x}" ]
    [ -z "${GALLIUM_DRIVER+x}" ]
}
reject
add_gpu renderD128 0000:01:00.0 0x1002
add_gpu renderD129 0000:02:00.0 0x10de
export DRI_PRIME=1 MESA_LOADER_DRIVER_OVERRIDE=radeonsi
export LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe
reject
add_gpu renderD130 0000:00:02.0 0x8086
intel
rm "$root/dev/renderD128" "$root/dev/renderD129"
intel
rm "$root/dev/renderD130"
reject
printf '%s\n' 'GPU policy tests passed.'
