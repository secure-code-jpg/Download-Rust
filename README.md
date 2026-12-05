# Plain Download

Plain Download is a Rust and egui Flatpak for KDE Plasma on Wayland. Paste a YouTube
video link, select MP4 or MP3, and select Download. The KDE save dialog asks
where to save each download. Plain Download suggests a filename based on the
YouTube title. You can rename it in the dialog.

To download a playlist, paste its YouTube **Share playlist** link or copy the
link while playing a track in the playlist. Links that contain a playlist ID
download the playlist from the beginning. Choose a folder once. Plain Download
creates a separate subfolder and saves numbered MP4 or MP3 files in playlist
order, up to 5,000 entries. Videos that fail individually are skipped. The app
reports any skipped videos or errors and keeps files already saved if you
cancel. Use a watch link without the `list` parameter for a single video.

## Install on Intel x86_64 Linux

An Intel x86_64 CPU and an Intel GPU supported by Mesa Iris are required.
Non-Intel CPUs and GPUs and software OpenGL rendering are not supported.
A mixed-GPU system can run the app only when the Intel GPU is selected.

Install Flatpak and your distribution's KDE desktop portal
(`xdg-desktop-portal-kde`) first. In a Plasma Wayland session, run:

```sh
flatpak remote-add --user --if-not-exists flathub https://flathub.org/repo/flathub.flatpakrepo
flatpak install --user flathub org.freedesktop.Platform//26.08
flatpak install --user ./plain-download-x86_64.flatpak
flatpak run io.github.secure_code_jpg.PlainDownload
```

### Upgrading from Tube Save

Plain Download uses a new Flatpak application ID, `io.github.secure_code_jpg.PlainDownload`.
Existing installations of `io.github.tubesave.TubeSave` are separate and will not be
upgraded automatically. Install the new bundle and verify your saved files
before removing the old application. App-private settings and cached files
are not migrated automatically. Files saved outside the app's private data
remain in their selected locations.

Run `flatpak info --show-permissions io.github.secure_code_jpg.PlainDownload` to see the
network, Wayland, and DRI grants. The system portal handles file selection and
grants access to the selected document. KDE may create an empty destination
when the dialog is confirmed. Downloads stage in the app's private cache,
then the completed file is copied to the selected destination. A filesystem
failure during this final copy can leave a partial destination. Use **Save
again** to retry a single video from the complete staging file while the app is open.

## Build and update

Use current Rust/Cargo, Flatpak, flatpak-builder, and AppStream Compose. From the extracted source
directory, run `./build-flatpak.sh`. Cargo downloads and vendors the locked
Rust dependencies and Flatpak downloads the checksum-pinned native sources.
The sandboxed compilation uses the Freedesktop 26.08 SDK and its Rust extension.
See [SOURCES.md](SOURCES.md) for all bundled media dependencies.

**Check yt-dlp and FFmpeg updates** compares the bundled versions with the
latest stable releases from the yt-dlp GitHub API and the official FFmpeg
download page. The app contacts these sites only when you click the update
button. It contacts YouTube when you start a download, including to look up
a video title for the save dialog. To update the package, change
the release URLs and checksums in the manifest and the versions in
`versions.json`, rebuild, and install the new bundle.

## Resource use and hardened_malloc

The app processes one video at a time. MP4 copies compatible H.264 and AAC
streams. When conversion is needed, FFmpeg uses bounded software codec threads.
The application checks CPUID for the `GenuineIntel` CPU vendor before
initializing the interface. The Flatpak launcher requires an exposed Intel PCI
render node (vendor `0x8086`) and selects Mesa's Intel Iris driver. The application
rejects non-Intel and software OpenGL renderers at startup. There is no software
UI fallback. FFmpeg remains CPU-only and runs on the supported Intel CPU.

Flatpak's DRI permission is not vendor-specific: other devices can still be
visible inside the sandbox, and the host Wayland compositor may use another GPU.
The launcher is an application rendering policy, not kernel-level GPU isolation.
Direct developer runs bypass device selection but retain the CPU and renderer
checks. Virtual machines can report virtualized hardware identifiers. Test the
GPU-selection logic with `sh packaging/test-gpu-policy.sh` and the vendor checks
with `cargo test --locked`. Older Intel GPUs not supported by Iris may not work.

Files are staged on disk so RAM does not scale with the download size. yt-dlp plugins, user config, cache, and remote
JavaScript components are disabled.

The Rust executable uses the system allocator and dynamic glibc. A
hardened_malloc library you add must be reachable inside the sandbox and
compatible with the runtime's glibc. If you rebuild the package with your
library at `/app/lib/libhardened_malloc.so`, you can test it for one launch:

```sh
flatpak run --env=LD_PRELOAD=/app/lib/libhardened_malloc.so io.github.secure_code_jpg.PlainDownload
```

This preload is inherited by child processes with compatible dynamic linking.
The app does not bundle an allocator library or require a host directory grant.

## Build verification

The previous Tube Save x86_64 bundle was compiled on Debian 13 and exported
with Flatpak tools for the Freedesktop 26.08 runtime. The renamed Plain
Download bundle needs a fresh build and sandbox launch verification. The
manifest-based build above is the SDK build path.
