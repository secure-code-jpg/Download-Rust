use crate::{Event, helper};
use std::{
    env, fmt, fs,
    io::{BufRead, BufReader, Read},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use tempfile::TempDir;
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Mp4,
    Mp3,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mp3 => "mp3",
        }
    }
}

pub fn safe_filename_component(value: &str, fallback: &str) -> String {
    let mut name = String::with_capacity(value.len().min(180));
    for character in value.chars() {
        let character = if character.is_control() || matches!(character, '/' | '\\') {
            '-'
        } else {
            character
        };
        if name.len() + character.len_utf8() > 180 {
            break;
        }
        name.push(character);
    }
    let name = name.trim().trim_matches('.').trim();
    if name.is_empty() {
        fallback.to_owned()
    } else {
        name.to_owned()
    }
}

pub struct PreparedVideo {
    directory: TempDir,
    pub title: String,
}

pub(crate) struct Downloaded {
    directory: TempDir,
    input: PathBuf,
    name: String,
}

pub struct Staged {
    _directory: TempDir,
    pub file: PathBuf,
    pub name: String,
}

pub struct PlaylistEntry {
    pub id: String,
    pub title: String,
}

pub struct PlaylistData {
    pub title: String,
    pub entries: Vec<PlaylistEntry>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum JobError {
    Cancelled,
    Portal,
    PortalTimeout,
    EmptyPlaylist,
    Destination,
    Storage,
    Space,
    Save,
    SaveSpace,
    MissingTool,
    IpChallenge,
    RateLimit,
    Forbidden,
    Network,
    AgeRestricted,
    Private,
    Region,
    Copyright,
    Unavailable,
    Live,
    Extractor,
    NoFormats,
    Conversion,
    Download,
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "Canceled.",
            Self::Portal => "The desktop save dialog failed. Check that the KDE file chooser portal is running.",
            Self::PortalTimeout => "The save dialog did not respond. Try again.",
            Self::EmptyPlaylist => "The playlist has no available videos.",
            Self::Destination => "KDE did not return a local destination through the document portal. Choose another destination.",
            Self::Storage => "The app could not create or read its private working files.",
            Self::Space => "The app ran out of private storage while preparing the download.",
            Self::Save => "The selected destination could not be written.",
            Self::SaveSpace => "The destination is out of space or over quota.",
            Self::MissingTool => "A bundled media tool could not start. Reinstall the Flatpak.",
            Self::IpChallenge => "YouTube asked this connection to verify it is human. YouTube may be limiting your IP address.",
            Self::RateLimit => "YouTube rate-limited this connection (HTTP 429). Try again later.",
            Self::Forbidden => "YouTube refused the request (HTTP 403). The connection or media stream may be restricted.",
            Self::Network => "Could not reach YouTube. Check your internet connection and try again.",
            Self::AgeRestricted => "This video requires age verification.",
            Self::Private => "This video is private or requires an account with access.",
            Self::Region => "YouTube reports this video is unavailable in your region.",
            Self::Copyright => "YouTube reports a copyright or rights-holder restriction.",
            Self::Unavailable => "YouTube reports this video is unavailable or has been removed.",
            Self::Live => "Active and upcoming livestreams are outside the supported download formats.",
            Self::Extractor => "yt-dlp could not read YouTube’s response. Check whether a newer yt-dlp version is available.",
            Self::NoFormats => "YouTube did not provide a downloadable audio or video format.",
            Self::Conversion => "FFmpeg could not prepare the chosen MP4 or MP3 file.",
            Self::Download => "The YouTube download failed. Try again or check for a newer yt-dlp version.",
        })
    }
}

fn youtube_url(input: &str) -> Option<Url> {
    let url = Url::parse(input.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    Some(url)
}

pub fn video_id(input: &str) -> Option<String> {
    let url = youtube_url(input)?;
    let parts: Vec<_> = url.path_segments()?.collect();
    let id = match (url.host_str()?, parts.as_slice()) {
        ("youtu.be", [id] | [id, ""]) => (*id).into(),
        ("youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com", ["watch"]) => {
            let mut ids = url.query_pairs().filter(|(key, _)| key == "v");
            let id = ids.next()?.1;
            if ids.next().is_some() {
                return None;
            }
            id.into_owned()
        }
        (
            "youtube.com" | "www.youtube.com" | "m.youtube.com",
            ["shorts" | "live" | "embed", id],
        )
        | ("youtube-nocookie.com" | "www.youtube-nocookie.com", ["embed", id]) => (*id).into(),
        _ => return None,
    };
    valid_video_id(&id).then_some(id)
}

fn valid_video_id(id: &str) -> bool {
    id.len() == 11 && identifier_chars(id)
}

fn identifier_chars(id: &str) -> bool {
    id.bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

pub fn playlist_id(input: &str) -> Option<String> {
    let url = youtube_url(input)?;
    match (url.host_str()?, url.path()) {
        (
            "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com",
            "/playlist" | "/playlist/",
        ) => {}
        (
            "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtu.be",
            _,
        ) if video_id(input).is_some() => {}
        _ => return None,
    }
    let mut ids = url.query_pairs().filter(|(key, _)| key == "list");
    let id = ids.next()?.1;
    (ids.next().is_none() && (2..=128).contains(&id.len()) && identifier_chars(&id))
        .then(|| id.into_owned())
}

pub fn prepare_video(id: &str, cancel: &AtomicBool) -> Result<PreparedVideo, JobError> {
    let directory = job_directory()?;
    let mut command = youtube_command();
    command
        .current_dir(directory.path())
        .env("TMPDIR", directory.path())
        .args([
            "--no-playlist",
            "--skip-download",
            "--no-simulate",
            "--no-colors",
            "--write-info-json",
            "--output",
            "source.%(ext)s",
            "--print",
            "before_dl:%(title)j",
            "--use-extractors",
            "Youtube",
            "--",
        ])
        .arg(format!("https://www.youtube.com/watch?v={id}"));
    let output = run(&mut command, cancel, JobError::Download, |_| {})?;
    let title = output
        .lines()
        .find_map(|line| serde_json::from_str::<String>(line).ok())
        .filter(|title| !title.trim().is_empty())
        .ok_or(JobError::Download)?;
    Ok(PreparedVideo { directory, title })
}

pub fn playlist_entries(id: &str, cancel: &AtomicBool) -> Result<PlaylistData, JobError> {
    let mut command = youtube_command();
    command
        .args([
            "--flat-playlist",
            "--yes-playlist",
            "--skip-download",
            "--playlist-end",
            "5000",
            "--no-colors",
            "--print",
            "%(id)s\t%(title)j\t%(playlist_title)j",
            "--use-extractors",
            "youtube:tab,youtube",
            "--",
        ])
        .arg(format!("https://www.youtube.com/playlist?list={id}"));
    let data = Mutex::new((None::<String>, Vec::<PlaylistEntry>::new()));
    run(&mut command, cancel, JobError::Download, |line| {
        let mut fields = line.splitn(3, '\t');
        let Some(video_id) = fields.next() else {
            return;
        };
        if !valid_video_id(video_id) {
            return;
        }
        let title = fields
            .next()
            .and_then(|value| serde_json::from_str::<String>(value).ok())
            .unwrap_or_else(|| format!("YouTube-{video_id}"));
        let playlist_title = fields
            .next()
            .and_then(|value| serde_json::from_str::<String>(value).ok())
            .filter(|value| !value.trim().is_empty());
        let mut data = data.lock().expect("playlist metadata");
        if data.0.is_none() {
            data.0 = playlist_title;
        }
        data.1.push(PlaylistEntry {
            id: video_id.to_owned(),
            title,
        });
    })?;
    let (title, entries) = data.into_inner().expect("playlist metadata");
    if entries.is_empty() {
        return Err(JobError::EmptyPlaylist);
    }
    Ok(PlaylistData {
        title: title.unwrap_or_else(|| format!("YouTube-{id}")),
        entries,
    })
}

fn youtube_command() -> Command {
    let mut command = Command::new(helper("yt-dlp/yt-dlp"));
    command.args([
        "--ignore-config",
        "--no-plugin-dirs",
        "--no-remote-components",
        "--no-cache-dir",
        "--no-js-runtimes",
        "--socket-timeout",
        "15",
        "--retries",
        "2",
    ]);
    command
        .arg("--js-runtimes")
        .arg(format!("deno:{}", helper("deno").display()));
    command
}

fn classify(line: &str) -> Option<JobError> {
    let s = line.to_ascii_lowercase().replace('’', "'");
    let error = if s.contains("no space left") || s.contains("disk quota exceeded") {
        JobError::Space
    } else if s.contains("http error 429") || s.contains("http status 429") || s.contains("too many requests") {
        JobError::RateLimit
    } else if s.contains("not a bot")
        || s.contains("ip address is blocked")
        || s.contains("ip has been blocked")
        || s.contains("ip address has been blocked")
        || s.contains("ip address is temporarily blocked")
    {
        JobError::IpChallenge
    } else if s.contains("confirm your age")
        || s.contains("age-restricted")
        || s.contains("age restricted")
    {
        JobError::AgeRestricted
    } else if s.contains("private video")
        || s.contains("members-only")
        || s.contains("sign in to view")
    {
        JobError::Private
    } else if s.contains("your country")
        || s.contains("your region")
        || s.contains("geo-restricted")
    {
        JobError::Region
    } else if s.contains("copyright") || s.contains("rights holder") {
        JobError::Copyright
    } else if s.contains("does not pass filter (live_status")
        || s.contains("live event will begin")
        || s.contains("upcoming premiere")
    {
        JobError::Live
    } else if s.contains("video unavailable")
        || s.contains("has been removed")
        || s.contains("video is unavailable")
    {
        JobError::Unavailable
    } else if s.contains("http error 403") || s.contains("http status 403") {
        JobError::Forbidden
    } else if s.contains("timed out")
        || s.contains("resolve host")
        || s.contains("getaddrinfo")
        || s.contains("connection refused")
        || s.contains("connection reset")
        || s.contains("temporary failure in name resolution")
        || s.contains("unable to connect to proxy")
        || s.contains("network is unreachable")
        || s.contains("certificate verify")
    {
        JobError::Network
    } else if s.contains("challenge solving failed")
        || s.contains("unable to extract")
        || s.contains("javascript runtime")
    {
        JobError::Extractor
    } else if s.contains("requested format is not available") || s.contains("no video formats") {
        JobError::NoFormats
    } else {
        return None;
    };
    Some(error)
}

fn io_error(error: std::io::Error) -> JobError {
    match error.raw_os_error() {
        Some(libc::ENOSPC | libc::EDQUOT) => JobError::Space,
        _ => JobError::Storage,
    }
}

fn job_directory() -> Result<TempDir, JobError> {
    let cache = env::var_os("XDG_CACHE_HOME").ok_or(JobError::Storage)?;
    let directory = PathBuf::from(cache).join("plain-download");
    fs::create_dir_all(&directory).map_err(io_error)?;
    tempfile::Builder::new()
        .prefix("job-")
        .tempdir_in(directory)
        .map_err(io_error)
}

pub fn download(
    id: &str,
    format: Format,
    name: String,
    prepared: Option<PreparedVideo>,
    cancel: &AtomicBool,
    notify: &(impl Fn(Event) + Sync),
) -> Result<Staged, JobError> {
    let downloaded = fetch_video(id, format, name, prepared, cancel, notify)?;
    finish_video(downloaded, format, cancel, notify)
}

// Keep network fetching separate from conversion so playlists can overlap stages.
pub(crate) fn fetch_video(
    id: &str,
    format: Format,
    name: String,
    prepared: Option<PreparedVideo>,
    cancel: &AtomicBool,
    notify: &(impl Fn(Event) + Sync),
) -> Result<Downloaded, JobError> {
    let metadata_path = prepared
        .as_ref()
        .map(|video| video.directory.path().join("source.info.json"));
    let directory = match prepared {
        Some(video) => video.directory,
        None => job_directory()?,
    };
    let mut command = youtube_command();
    let selector = match format {
        Format::Mp4 => {
            "bv[height<=1080][vcodec^=avc1]+ba[acodec^=mp4a]/b[height<=1080][vcodec^=avc1][acodec^=mp4a]/bv[height<=1080]+ba/b[height<=1080]"
        }
        Format::Mp3 => "ba/b",
    };
    command
        .current_dir(directory.path())
        .env("TMPDIR", directory.path())
        .args([
            "--no-playlist",
            "--no-mtime",
            "--no-colors",
            "--progress",
            "--newline",
            "--progress-delta",
            "0.4",
            "--progress-template",
            "download:plaindownload:%(progress._percent_str)s",
            "--use-extractors",
            "Youtube",
            "--fragment-retries",
            "2",
            "--downloader",
            "native",
            "--concurrent-fragments",
            "1",
            "--match-filters",
            "live_status != is_live & live_status != is_upcoming",
            "--merge-output-format",
            "mkv",
            "--output",
            "media.%(ext)s",
            "--format",
            selector,
        ])
        .arg("--ffmpeg-location")
        .arg(helper("ffmpeg"));
    if let Some(path) = metadata_path.as_ref().filter(|path| {
        fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
    }) {
        // Raise download errors so yt-dlp can retry with the original URL
        // if the saved media URLs have expired while the picker was open.
        command
            .arg("--abort-on-error")
            .arg("--load-info-json")
            .arg(path);
    } else {
        command
            .arg("--")
            .arg(format!("https://www.youtube.com/watch?v={id}"));
    }

    notify(Event::Working("Downloading from YouTube"));
    let log = run(&mut command, cancel, JobError::Download, |line| {
        if let Some(value) = line
            .strip_prefix("plaindownload:")
            .and_then(|value| value.trim().strip_suffix('%'))
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite())
        {
            notify(Event::Progress((value / 100.0).clamp(0.0, 1.0)));
        }
    });
    if let Some(path) = metadata_path {
        let _ = fs::remove_file(path);
    }
    let log = log?;
    let input = downloaded_file(directory.path()).map_err(|error| {
        if error == JobError::NoFormats
            && log
                .lines()
                .any(|line| classify(line) == Some(JobError::Live))
        {
            JobError::Live
        } else {
            error
        }
    })?;
    Ok(Downloaded { directory, input, name })
}

pub(crate) fn finish_video(
    downloaded: Downloaded,
    format: Format,
    cancel: &AtomicBool,
    notify: &(impl Fn(Event) + Sync),
) -> Result<Staged, JobError> {
    let Downloaded { directory, input, name } = downloaded;
    let file = directory
        .path()
        .join(format!("finished.{}", format.extension()));
    notify(Event::Working(match format {
        Format::Mp4 => "Preparing MP4",
        Format::Mp3 => "Encoding MP3",
    }));
    convert(format, &input, &file, cancel)?;
    let metadata = fs::symlink_metadata(&file).map_err(io_error)?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(JobError::Conversion);
    }
    let _ = fs::remove_file(input);
    Ok(Staged {
        _directory: directory,
        file,
        name,
    })
}

fn downloaded_file(directory: &Path) -> Result<PathBuf, JobError> {
    let mut found = None;
    for entry in fs::read_dir(directory).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let path = entry.path();
        if path.file_stem().is_some_and(|stem| stem == "media")
            && path
                .extension()
                .is_some_and(|ext| ext != "part" && ext != "ytdl")
            && entry.file_type().map_err(io_error)?.is_file()
            && entry.metadata().map_err(io_error)?.len() > 0
        {
            if found.replace(path).is_some() {
                return Err(JobError::Storage);
            }
        }
    }
    found.ok_or(JobError::NoFormats)
}

fn convert(
    format: Format,
    input: &Path,
    output: &Path,
    cancel: &AtomicBool,
) -> Result<(), JobError> {
    let mut ffmpeg = Command::new(helper("ffmpeg"));
    ffmpeg
        .args([
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-n",
            "-threads",
            "2",
            "-filter_threads",
            "1",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov,matroska,webm,mpegts,flv,ogg,aac,mp3,wav",
            "-i",
        ])
        .arg(input)
        .args(["-map_metadata", "-1", "-map_chapters", "-1"]);
    match format {
        Format::Mp3 => {
            ffmpeg.args([
                "-map",
                "0:a:0",
                "-c:a",
                "libmp3lame",
                "-q:a",
                "0",
                "-threads",
                "1",
            ]);
        }
        Format::Mp4 => {
            let codecs = probe(input, cancel)?;
            ffmpeg.args(["-map", "0:v:0", "-map", "0:a:0", "-movflags", "+faststart"]);
            if codecs.0 {
                ffmpeg.args(["-c:v", "copy"]);
            } else {
                ffmpeg.args([
                    "-c:v",
                    "libx264",
                    "-preset",
                    "veryfast",
                    "-crf",
                    "22",
                    "-pix_fmt",
                    "yuv420p",
                    "-vf",
                    "pad=ceil(iw/2)*2:ceil(ih/2)*2",
                    "-threads:v",
                    "2",
                ]);
            }
            if codecs.1 {
                ffmpeg.args(["-c:a", "copy"]);
            } else {
                ffmpeg.args(["-c:a", "aac", "-b:a", "160k", "-threads:a", "1"]);
            }
        }
    }
    ffmpeg.arg(output);
    run(&mut ffmpeg, cancel, JobError::Conversion, |_| {}).map(|_| ())
}

fn probe(input: &Path, cancel: &AtomicBool) -> Result<(bool, bool), JobError> {
    let mut ffprobe = Command::new(helper("ffprobe"));
    ffprobe
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov,matroska,webm,mpegts,flv,ogg,aac,mp3,wav",
            "-show_entries",
            "stream=codec_name,codec_type",
            "-of",
            "json",
        ])
        .arg(input);
    let output = run(&mut ffprobe, cancel, JobError::Conversion, |_| {})?;
    let info: serde_json::Value =
        serde_json::from_str(&output).map_err(|_| JobError::Conversion)?;
    let streams = info["streams"].as_array().ok_or(JobError::Conversion)?;
    let codec = |kind| {
        streams
            .iter()
            .find(|stream| stream["codec_type"] == kind)
            .and_then(|stream| stream["codec_name"].as_str())
    };
    Ok((
        codec("video") == Some("h264"),
        codec("audio") == Some("aac"),
    ))
}

fn scan(pipe: impl Read, mut line: impl FnMut(&str)) {
    let mut reader = BufReader::new(pipe);
    let mut bytes = Vec::with_capacity(4096);
    loop {
        bytes.clear();
        match reader.by_ref().take(4096).read_until(b'\n', &mut bytes) {
            Ok(0) | Err(_) => break,
            Ok(4096) if bytes.last() != Some(&b'\n') => {
                if reader.skip_until(b'\n').is_err() {
                    break;
                }
            }
            Ok(_) => line(String::from_utf8_lossy(&bytes).trim()),
        }
    }
}

fn run(
    command: &mut Command,
    cancel: &AtomicBool,
    fallback: JobError,
    progress: impl Fn(&str) + Send,
) -> Result<String, JobError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(JobError::Cancelled);
    }
    let mut child = command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| JobError::MissingTool)?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    thread::scope(|scope| {
        let output = scope.spawn(move || {
            let mut text = String::new();
            let mut error = None;
            scan(stdout, |line| {
                progress(line);
                if text.len() + line.len() < 16 * 1024 {
                    text.push_str(line);
                    text.push('\n');
                }
                if let Some(found) = classify(line) {
                    error = Some(found);
                }
            });
            (text, error)
        });
        let errors = scope.spawn(|| {
            let mut error = None;
            scan(stderr, |line| {
                if let Some(found) = classify(line) {
                    error = Some(found);
                }
            });
            error
        });
        let result = loop {
            let canceled = cancel.load(Ordering::Relaxed);
            if canceled {
                // The unreaped child owns a separate process group, including FFmpeg and Deno.
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                let _ = child.wait();
                break Err(JobError::Cancelled);
            }
            // Keep the leader unreaped until its descendants release both pipes, so
            // cancellation can still signal the process group if a descendant stalls.
            if output.is_finished() && errors.is_finished() {
                match child.try_wait() {
                    Ok(Some(status)) => break Ok(status),
                    Ok(None) => {}
                    Err(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break Err(JobError::Download);
                    }
                }
            }
            thread::sleep(Duration::from_millis(100));
        };
        let (output, stdout_error) = output.join().expect("stdout reader");
        let stderr_error = errors.join().expect("stderr reader");
        if result?.success() {
            Ok(output)
        } else {
            Err(stderr_error.or(stdout_error).unwrap_or(fallback))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_youtube_titles_for_safe_paths() {
        assert_eq!(
            safe_filename_component("  Best Beatles Songs  ", "fallback"),
            "Best Beatles Songs"
        );
        assert_eq!(
            safe_filename_component("../Hey/Jude", "fallback"),
            "-Hey-Jude"
        );
        assert_eq!(safe_filename_component("...", "fallback"), "fallback");
    }

    #[test]
    fn recognizes_youtube_playlist_and_watch_links() {
        let list = "PLabc_XYZ-123";
        for host in [
            "youtube.com",
            "www.youtube.com",
            "m.youtube.com",
            "music.youtube.com",
        ] {
            let url = format!("https://{host}/playlist?list={list}&si=ignored");
            assert_eq!(playlist_id(&url).as_deref(), Some(list));
        }
        for url in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLabc&index=3",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=PLabc",
            "https://youtu.be/dQw4w9WgXcQ?list=PLabc&si=ignored",
            "https://m.youtube.com/playlist/?list=PLabc",
        ] {
            assert_eq!(playlist_id(url).as_deref(), Some("PLabc"));
        }
        for url in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=invalid&list=PLabc",
            "https://www.youtube.com/redirect?v=dQw4w9WgXcQ&list=PLabc",
            "https://youtu.be/dQw4w9WgXcQ?list=PLabc&list=PLxyz",
            "https://youtube.com.evil.example/playlist?list=PLabc",
            "https://youtube.com/playlist?list=PLabc&list=PLxyz",
            "https://youtube.com/playlist?list=PL%2Fabc",
            "https://youtube.com/playlist?list=PL%0Aabc",
            "https://youtube.com:444/playlist?list=PLabc",
        ] {
            assert_eq!(playlist_id(url), None);
        }
    }

    #[test]
    fn restricts_urls_to_single_youtube_videos() {
        for url in [
            "https://youtu.be/dQw4w9WgXcQ?t=10",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLabc",
            "https://m.youtube.com/shorts/dQw4w9WgXcQ",
        ] {
            assert_eq!(video_id(url).as_deref(), Some("dQw4w9WgXcQ"));
        }
        for url in [
            "file:///etc/passwd",
            "https://youtube.com.example.org/watch?v=dQw4w9WgXcQ",
            "https://youtube.com@evil.example/watch?v=dQw4w9WgXcQ",
            "https://youtube.com:444/watch?v=dQw4w9WgXcQ",
            "https://youtube.com/playlist?list=dQw4w9WgXcQ",
            "https://youtu.be/dQw4w9WgXcQ/other",
            "https://youtube.com/watch?v=dQw4w9WgXcQ&v=aaaaaaaaaaa",
        ] {
            assert_eq!(video_id(url), None);
        }
    }

    #[test]
    fn distinguishes_youtube_challenge_from_http_errors() {
        assert_eq!(
            classify("Sign in to confirm you’re not a bot"),
            Some(JobError::IpChallenge)
        );
        assert_eq!(
            classify("HTTP Error 429: Too Many Requests"),
            Some(JobError::RateLimit)
        );
        assert_eq!(
            classify("HTTP Error 403: Forbidden"),
            Some(JobError::Forbidden)
        );
        assert_eq!(
            classify("This IP address has been blocked"),
            Some(JobError::IpChallenge)
        );
        assert_eq!(
            classify("HTTP status 429"),
            Some(JobError::RateLimit)
        );
        assert_eq!(
            classify("Connection reset by peer"),
            Some(JobError::Network)
        );
    }

    #[test]
    fn cancels_after_helper_exits_with_an_open_output_pipe() {
        let cancel = AtomicBool::new(false);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        thread::scope(|scope| {
            let cancel = &cancel;
            scope.spawn(move || {
                let mut command = Command::new("/bin/sh");
                command.args(["-c", "sleep 4 & printf 'ready\n'"]);
                let result = run(&mut command, cancel, JobError::Download, |line| {
                    if line == "ready" {
                        let _ = ready_tx.send(());
                    }
                });
                let _ = result_tx.send(result);
            });
            ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            thread::sleep(Duration::from_millis(300));
            cancel.store(true, Ordering::Relaxed);
            assert_eq!(
                result_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
                Err(JobError::Cancelled)
            );
        });
    }

    #[test]
    fn ffmpeg_converts_test_clip_to_requested_formats() {
        if option_env!("PLAIN_DOWNLOAD_HELPER_DIR").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input.mkv");
        let status = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=128x72:rate=5",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440",
                "-t",
                "1",
                "-c:v",
                "libvpx",
                "-threads",
                "1",
                "-c:a",
                "libopus",
            ])
            .arg(&input)
            .status()
            .unwrap();
        assert!(status.success());
        let cancel = AtomicBool::new(false);
        let mp4 = dir.path().join("clip.mp4");
        let mp3 = dir.path().join("clip.mp3");
        convert(Format::Mp4, &input, &mp4, &cancel).unwrap();
        convert(Format::Mp3, &input, &mp3, &cancel).unwrap();
        assert_eq!(probe(&mp4, &cancel).unwrap(), (true, true));
        assert!(fs::metadata(mp3).unwrap().len() > 0);
    }
}
