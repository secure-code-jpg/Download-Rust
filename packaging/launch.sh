#!/bin/sh
set -eu
. /app/lib/plain-download/gpu-policy.sh

# Require an exposed Intel render node before starting the application.
if ! configure_gpu /sys/class/drm /dev/dri; then
    printf '%s\n' 'Plain Download requires a supported Intel GPU.' >&2
    exit 1
fi

# Restrict EGL dispatch to Mesa.
for mesa in /usr/lib/x86_64-linux-gnu/GL/default/glvnd/egl_vendor.d/50_mesa.json \
            /usr/lib/x86_64-linux-gnu/GL/default/share/glvnd/egl_vendor.d/50_mesa.json \
            /usr/share/glvnd/egl_vendor.d/50_mesa.json; do
    [ -r "$mesa" ] || continue
    export __EGL_VENDOR_LIBRARY_FILENAMES="$mesa"
    exec /app/lib/plain-download/plain-download "$@"
done
printf '%s\n' 'Plain Download: Mesa EGL is unavailable.' >&2
exit 1
