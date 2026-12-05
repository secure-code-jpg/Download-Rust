use std::time::Duration;

use serde_json::Value;

type Version = (u32, u32, u32);

fn version(text: &str) -> Option<Version> {
    let mut parts = text.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = match parts.next() {
        Some(part) => part.parse().ok()?,
        None => 0,
    };
    (parts.next().is_none()).then_some((major, minor, patch))
}

fn fetch(agent: &ureq::Agent, endpoint: &str) -> Option<String> {
    agent
        .get(endpoint)
        .header(
            "User-Agent",
            concat!("Plain-Download/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_string()
        .ok()
}

fn youtube(agent: &ureq::Agent) -> Option<String> {
    let body = fetch(
        agent,
        "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest",
    )?;
    let release: Value = serde_json::from_str(&body).ok()?;
    if release["draft"].as_bool()? || release["prerelease"].as_bool()? {
        return None;
    }
    let tag = release["tag_name"].as_str()?;
    version(tag)?;
    Some(tag.to_owned())
}

fn ffmpeg(agent: &ureq::Agent) -> Option<String> {
    let body = fetch(agent, "https://ffmpeg.org/download.html")?;
    latest_ffmpeg(&body).map(str::to_owned)
}

fn latest_ffmpeg(body: &str) -> Option<&str> {
    body.split("https://ffmpeg.org/releases/ffmpeg-")
        .skip(1)
        .filter_map(|text| text.split_once(".tar.xz").map(|(tag, _)| tag))
        .filter_map(|tag| Some((version(tag)?, tag)))
        .max_by_key(|(version, _)| *version)
        .map(|(_, tag)| tag)
}

fn describe(tool: &str, installed: &str, latest: Option<String>) -> String {
    match latest {
        Some(latest) if version(&latest) > version(installed) => {
            format!("{tool} {installed} · update available ({latest})")
        }
        Some(latest) if version(&latest) < version(installed) => {
            format!("{tool} {installed} · upstream reported {latest}")
        }
        Some(_) => format!("{tool} {installed} · up to date"),
        None => format!("{tool} {installed} · could not check for updates"),
    }
}

pub fn check() -> [String; 2] {
    let versions: Value =
        serde_json::from_str(include_str!("../versions.json")).expect("pinned versions");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .max_redirects(2)
        .build()
        .into();
    std::thread::scope(|scope| {
        let yt_dlp = scope.spawn(|| youtube(&agent));
        let ffmpeg = ffmpeg(&agent);
        [
            describe(
                "yt-dlp",
                versions["yt-dlp"].as_str().expect("yt-dlp version"),
                yt_dlp.join().expect("yt-dlp check"),
            ),
            describe(
                "FFmpeg",
                versions["FFmpeg"].as_str().expect("FFmpeg version"),
                ffmpeg,
            ),
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_stable_versions_numerically() {
        let html = "https://ffmpeg.org/releases/ffmpeg-9.2-dev.tar.xz
                    https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz
                    https://ffmpeg.org/releases/ffmpeg-9.0.10.tar.xz";
        assert_eq!(latest_ffmpeg(html), Some("9.1"));
        assert!(version("2026.11.23") > version("2026.9.9"));
        assert_eq!(version("9.1"), version("9.1.0"));
    }

    #[test]
    #[ignore = "makes live requests to GitHub and ffmpeg.org"]
    fn upstreams_return_versions() {
        let results = check();
        eprintln!("{results:?}");
        assert!(
            results
                .iter()
                .all(|result| !result.contains("could not check"))
        );
    }
}
