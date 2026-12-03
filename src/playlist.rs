use crate::{
    Event,
    media::{self, Format, JobError},
    portal,
};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub fn download(
    id: &str,
    format: Format,
    parent: &Path,
    cancel: &AtomicBool,
    notify: &(impl Fn(Event) + Sync),
) {
    notify(Event::Working("Reading YouTube playlist"));
    let playlist = match media::playlist_entries(id, cancel) {
        Ok(playlist) => playlist,
        Err(error) => {
            notify(Event::Failed(error, None));
            return;
        }
    };
    let folder = match portal::playlist_folder(
        parent,
        &media::safe_filename_component(&playlist.title, &format!("YouTube-{id}")),
    ) {
        Ok(folder) => folder,
        Err(error) => {
            notify(Event::Failed(error, None));
            return;
        }
    };

    let total = playlist.entries.len();
    let mut saved = 0;
    let mut skipped = 0;
    let mut first_skip = None;
    let mut stopped = None;
    let mut used_names = std::collections::HashSet::new();
    for (index, entry) in playlist.entries.into_iter().enumerate() {
        let number = index + 1;
        notify(Event::PlaylistItem(number, total));
        let base = media::safe_filename_component(
            &entry.title,
            &format!("YouTube-{}", entry.id),
        );
        let mut name = format!("{base}.{}", format.extension());
        let mut suffix = 2usize;
        while !used_names.insert(name.to_lowercase()) {
            name = format!("{base} ({suffix}).{}", format.extension());
            suffix += 1;
        }
        let staged = match media::download(&entry.id, format, name, cancel, notify) {
            Ok(staged) => staged,
            Err(
                error @ (JobError::Private
                | JobError::AgeRestricted
                | JobError::Region
                | JobError::Copyright
                | JobError::Live
                | JobError::Unavailable
                | JobError::NoFormats
                | JobError::Conversion
                | JobError::Forbidden
                | JobError::Download),
            ) => {
                skipped += 1;
                first_skip.get_or_insert(error);
                continue;
            }
            Err(error) => {
                stopped = Some(error);
                break;
            }
        };
        if cancel.load(Ordering::Relaxed) {
            stopped = Some(JobError::Cancelled);
            break;
        }
        notify(Event::Working("Saving"));
        if let Err(error) = portal::save_playlist_item(&staged.file, &folder.join(&staged.name)) {
            stopped = Some(error);
            break;
        }
        saved += 1;
    }
    if saved == 0 {
        let _ = std::fs::remove_dir(&folder);
    }
    let mut message = format!("Playlist saved {saved} of {total} videos.");
    if let Some(error) = first_skip {
        message.push_str(&format!(" Skipped {skipped}. {error}"));
    }
    if let Some(error) = stopped {
        message.push_str(&format!(" {error}"));
    }
    notify(Event::Complete(message));
}
