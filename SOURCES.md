# Bundled components

The Flatpak manifest records the release URL and SHA-256 for each downloaded
build input. Cargo.lock records the Rust dependency versions and checksums.
The Qt/KDE desktop portal belongs to the host system.

- [Plain Download source](./README.md) is supplied in the accompanying source archive.
- [yt-dlp 2026.11.23 source and official binaries](https://github.com/yt-dlp/yt-dlp/releases/tag/2026.11.23).
  The official Linux onedir release bundles CPython, yt-dlp-ejs, and Python libraries.
  See its bundled `_internal/THIRD_PARTY_LICENSES.txt` for component notices.
- [Deno 2.9.8 source and official binaries](https://github.com/denoland/deno/releases/tag/v2.9.8).
- [FFmpeg 9.1 source](https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz), built
  with [x264](https://github.com/mirror/x264/tree/31e19f92f00c7003fa115047ce50978bc98c3a0d)
  and [LAME 3.100](https://sourceforge.net/projects/lame/files/lame/3.100/).
- [NASM 3.02](https://www.nasm.us/pub/nasm/releasebuilds/3.02/) is a build-only dependency.
