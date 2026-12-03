use crate::media::JobError;
use ashpd::{
    desktop::{ResponseError, file_chooser::SelectedFiles},
    documents::Documents,
};
use std::{
    fs::{File, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
};
use url::Url;

pub fn choose(name: &str) -> Result<PathBuf, JobError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| JobError::Portal)?;
    runtime.block_on(async {
        let request = SelectedFiles::save_file()
            .title("Save YouTube download")
            .current_name(name)
            .send()
            .await
            .map_err(portal_error)?;
        let result = request.response().map_err(portal_error)?;
        let [uri] = result.uris() else {
            return Err(JobError::Portal);
        };
        let path = Url::parse(&uri.to_string())
            .ok()
            .and_then(|uri| uri.to_file_path().ok())
            .ok_or(JobError::Destination)?;
        let mount = Documents::new()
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
    })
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
    write().map_err(|err| match err.raw_os_error() {
        Some(libc::ENOSPC | libc::EDQUOT) => JobError::SaveSpace,
        _ => JobError::Save,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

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
