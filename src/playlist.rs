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
    let entries = match media::playlist_entries(id, cancel) {
        Ok(entries) => entries,
        Err(error) => {
            notify(Event::Failed(error, None));
            return;
        }
    };
    let folder = match portal::playlist_folder(parent, id) {
        Ok(folder) => folder,
        Err(error) => {
            notify(Event::Failed(error, None));
            return;
        }
    };

    let total = entries.len();
    let width = total.to_string().len().max(3);
    let mut saved = 0;
    let mut skipped = 0;
    let mut first_skip = None;
    let mut stopped = None;
    for (index, id) in entries.into_iter().enumerate() {
        let number = index + 1;
        notify(Event::PlaylistItem(number, total));
        let name = format!("{number:0width$}-YouTube-{id}.{}", format.extension());
        let staged = match media::download(&id, format, name, cancel, notify) {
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
