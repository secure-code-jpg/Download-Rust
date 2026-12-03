use crate::media::JobError;
use ashpd::{
    desktop::{ResponseError, file_chooser::SelectedFiles},
    documents::Documents,
};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use url::Url;

pub fn choose(name: Option<&str>, cancel: &AtomicBool) -> Result<PathBuf, JobError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| JobError::Portal)?;
    runtime.block_on(async {
        let request = async {
            // ashpd's default session connection is cached process-wide. Its Tokio tasks
            // would stop when this job's runtime drops, so use a connection owned by this request.
            let connection = ashpd::zbus::Connection::session()
                .await
                .map_err(|_| JobError::Portal)?;
            let request = if let Some(name) = name {
                SelectedFiles::save_file()
                    .title("Save YouTube download")
                    .current_name(name)
                    .connection(Some(connection.clone()))
                    .send()
                    .await
            } else {
                SelectedFiles::open_file()
                    .title("Choose a folder for the YouTube playlist")
                    .accept_label("Select folder")
                    .directory(true)
                    .connection(Some(connection.clone()))
                    .send()
                    .await
            }
            .map_err(portal_error)?;
            let result = request.response().map_err(portal_error)?;
            let [uri] = result.uris() else {
                return Err(JobError::Portal);
            };
            let path = Url::parse(&uri.to_string())
                .ok()
                .and_then(|uri| uri.to_file_path().ok())
                .ok_or(JobError::Destination)?;
            let mount = Documents::with_connection(connection)
                .await
                .map_err(portal_error)?
                .mount_point()
                .await
                .map_err(portal_error)?;
            let relative = path
                .strip_prefix(mount.as_ref())
                .map_err(|_| JobError::Destination)?;
            let mut components = relative.components();
            if !matches!(
                (components.next(), components.next(), components.next()),
                (Some(Component::Normal(_)), Some(Component::Normal(_)), None)
            ) {
                return Err(JobError::Destination);
            }
            Ok(path)
        };
        let mut request = std::pin::pin!(request);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(JobError::Cancelled);
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(JobError::PortalTimeout);
            }
            if let Ok(result) = tokio::time::timeout_at(
                deadline.min(now + Duration::from_millis(100)),
                request.as_mut(),
            )
            .await
            {
                return result;
            }
        }
    })
}

pub fn playlist_folder(parent: &Path, title: &str) -> Result<PathBuf, JobError> {
    for number in 1..=1000 {
        let name = if number == 1 {
            title.to_owned()
        } else {
            format!("{title} ({number})")
        };
        let path = parent.join(name);
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(save_error(error)),
        }
    }
    Err(JobError::Save)
}

pub fn save_playlist_item(source: &Path, destination: &Path) -> Result<(), JobError> {
    let mut input = File::open(source).map_err(save_error)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(destination)
        .map_err(save_error)?;
    let result = io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
    if let Err(error) = result {
        drop(output);
        let _ = fs::remove_file(destination);
        return Err(save_error(error));
    }
    Ok(())
}

fn portal_error(error: ashpd::Error) -> JobError {
    match error {
        ashpd::Error::Response(ResponseError::Cancelled) => JobError::Cancelled,
        _ => JobError::Portal,
    }
}

pub fn save(source: &Path, destination: &Path) -> Result<(), JobError> {
    let write = || -> io::Result<()> {
        let mut input = File::open(source)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(destination)?;
        if !output.metadata()?.is_file() {
            return Err(io::Error::other("Destination is not a regular file"));
        }
        output.set_len(0)?;
        io::copy(&mut input, &mut output)?;
        output.sync_all()
    };
    write().map_err(save_error)
}

fn save_error(error: io::Error) -> JobError {
    match error.raw_os_error() {
        Some(libc::ENOSPC | libc::EDQUOT) => JobError::SaveSpace,
        _ => JobError::Save,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn puts_each_playlist_in_its_own_folder_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let first = playlist_folder(dir.path(), "Test Playlist").unwrap();
        let second = playlist_folder(dir.path(), "Test Playlist").unwrap();
        assert_eq!(first.file_name().unwrap(), "Test Playlist");
        assert_eq!(second.file_name().unwrap(), "Test Playlist (2)");
        let source = dir.path().join("input");
        let target = first.join("001-YouTube-example.mp4");
        fs::write(&source, b"completed video").unwrap();
        save_playlist_item(&source, &target).unwrap();
        fs::write(&source, b"replacement").unwrap();
        assert_eq!(save_playlist_item(&source, &target), Err(JobError::Save));
        assert_eq!(fs::read(&target).unwrap(), b"completed video");
    }

    #[test]
    fn overwrites_regular_file_and_rejects_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let target = dir.path().join("target");
        let link = dir.path().join("link");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"previous content").unwrap();
        symlink(&target, &link).unwrap();
        assert_eq!(save(&source, &link), Err(JobError::Save));
        assert_eq!(fs::read(&target).unwrap(), b"previous content");
        save(&source, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
    }
}
