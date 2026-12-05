#!/bin/sh
# Return a Mesa PCI selector for the first exposed Intel render node.
intel_render_pci() (
    for node in "$1"/renderD*; do
        [ -c "$2/${node##*/}" ] || continue
        IFS= read -r vendor < "$node/device/vendor" 2>/dev/null || continue
        [ "$vendor" = 0x8086 ] || continue
        device=$(readlink -f "$node/device") || continue
        slot=${device##*/}
        case "$slot" in
            [0-9a-f][0-9a-f][0-9a-f][0-9a-f]:[0-9a-f][0-9a-f]:[0-9a-f][0-9a-f].[0-7])
                printf 'pci-%s\n' "$(printf '%s' "$slot" | tr ':.' '_')"
                return 0
                ;;
        esac
    done
    return 1
)

configure_gpu() {
    unset DRI_PRIME MESA_LOADER_DRIVER_OVERRIDE LIBGL_ALWAYS_SOFTWARE GALLIUM_DRIVER
    if intel=$(intel_render_pci "$1" "$2"); then
        export DRI_PRIME="$intel" MESA_LOADER_DRIVER_OVERRIDE=iris
    else
        export LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe
    fi
}
