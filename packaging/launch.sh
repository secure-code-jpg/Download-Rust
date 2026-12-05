#!/bin/sh
set -eu
. /app/lib/plain-download/gpu-policy.sh

# Restrict EGL dispatch to the Mesa implementation, including software fallback.
for mesa in /usr/lib/x86_64-linux-gnu/GL/default/glvnd/egl_vendor.d/50_mesa.json \
            /usr/lib/x86_64-linux-gnu/GL/default/share/glvnd/egl_vendor.d/50_mesa.json \
            /usr/share/glvnd/egl_vendor.d/50_mesa.json; do
    [ -r "$mesa" ] || continue
    export __EGL_VENDOR_LIBRARY_FILENAMES="$mesa"
    configure_gpu /sys/class/drm /dev/dri
    exec /app/lib/plain-download/plain-download "$@"
done
printf '%s\n' 'Plain Download: Mesa EGL is unavailable.' >&2
exit 1
