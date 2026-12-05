use crate::{
    Event,
    media::{self, Format, JobError},
    portal,
};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

// Only errors specific to one video are recoverable. Local storage, missing
// helpers, destination errors and explicit cancellation must still stop the job.
fn skippable(error: &JobError) -> bool {
    matches!(
        error,
        JobError::IpChallenge
            | JobError::RateLimit
            | JobError::Forbidden
            | JobError::Network
            | JobError::Extractor
            | JobError::Private
            | JobError::AgeRestricted
            | JobError::Region
            | JobError::Copyright
            | JobError::Live
            | JobError::Unavailable
            | JobError::NoFormats
            | JobError::Conversion
            | JobError::Download
    )
}

fn cooldown(error: &JobError) -> Duration {
    match error {
        JobError::RateLimit | JobError::IpChallenge => Duration::from_secs(30),
        JobError::Network => Duration::from_secs(2),
        _ => Duration::ZERO,
    }
}

fn wait_before_next(delay: Duration, cancel: &AtomicBool) {
    let deadline = Instant::now() + delay;
    while !cancel.load(Ordering::Relaxed) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(Duration::from_millis(100)));
    }
}

#[derive(Default)]
struct Outcome {
    saved: usize,
    skipped: usize,
    connection_skips: usize,
    first_skip: Option<JobError>,
    stopped: Option<JobError>,
}

impl Outcome {
    fn record(&mut self, result: Result<(), JobError>) -> bool {
        match result {
            Ok(()) => self.saved += 1,
            Err(error) if skippable(&error) => {
                self.skipped += 1;
                if matches!(
                    error,
                    JobError::IpChallenge
                        | JobError::RateLimit
                        | JobError::Forbidden
                        | JobError::Network
                ) {
                    self.connection_skips += 1;
                }
                self.first_skip.get_or_insert(error);
            }
            Err(error) => {
                self.stopped.get_or_insert(error);
                return false;
            }
        }
        true
    }
}

fn finish_and_save(
    downloaded: media::Downloaded,
    format: Format,
    folder: &Path,
    cancel: &AtomicBool,
) -> Result<(), JobError> {
    // Only the foreground download publishes progress, so concurrent conversion
    // cannot overwrite the current video's progress bar.
    let staged = media::finish_video(downloaded, format, cancel, &|_| {})?;
    if cancel.load(Ordering::Relaxed) {
        return Err(JobError::Cancelled);
    }
    portal::save_playlist_item(&staged.file, &folder.join(&staged.name))
}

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
    let mut outcome = Outcome::default();
    let mut used_names = std::collections::HashSet::new();
    // At most one network fetch and one local conversion/save run at a time.
    // Join the previous worker before starting another conversion to bound disk,
    // CPU and memory use. No additional concurrent YouTube requests are created.
    thread::scope(|scope| {
        let mut previous: Option<thread::ScopedJoinHandle<'_, Result<(), JobError>>> = None;
        for (index, entry) in playlist.entries.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let number = index + 1;
            notify(Event::PlaylistItem(number, total));
            let base = media::safe_filename_component(&entry.title, &format!("YouTube-{}", entry.id));
            let mut name = format!("{base}.{}", format.extension());
            let mut suffix = 2usize;
            while !used_names.insert(name.to_lowercase()) {
                name = format!("{base} ({suffix}).{}", format.extension());
                suffix += 1;
            }
            let fetched = media::fetch_video(&entry.id, format, name, None, cancel, notify);

            if let Some(worker) = previous.take() {
                if !worker.is_finished() {
                    notify(Event::Working("Finishing previous video"));
                }
                if !outcome.record(worker.join().unwrap_or(Err(JobError::Storage))) {
                    break;
                }
            }
            match fetched {
                Ok(downloaded) => {
                    let folder = &folder;
                    previous = Some(scope.spawn(move || {
                        let result = finish_and_save(downloaded, format, folder, cancel);
                        // Abort an in-flight fetch on a fatal local error, not on
                        // a failed conversion or other individual-video error.
                        if let Err(error) = &result {
                            if !skippable(error) && *error != JobError::Cancelled {
                                cancel.store(true, Ordering::Relaxed);
                            }
                        }
                        result
                    }));
                }
                Err(error) => {
                    let delay = cooldown(&error);
                    if !outcome.record(Err(error)) {
                        break;
                    }
                    if number < total && !delay.is_zero() {
                        notify(Event::Working("Connection limited; waiting before next video"));
                        wait_before_next(delay, cancel);
                    }
                }
            }
        }
        if let Some(worker) = previous {
            if !worker.is_finished() {
                notify(Event::Working("Finishing last video"));
            }
            outcome.record(worker.join().unwrap_or(Err(JobError::Storage)));
        }
    });
    if cancel.load(Ordering::Relaxed) && outcome.stopped.is_none() {
        outcome.stopped = Some(JobError::Cancelled);
    }
    if outcome.saved == 0 {
        let _ = std::fs::remove_dir(&folder);
    }
    let mut message = format!("Playlist saved {} of {total} videos.", outcome.saved);
    if let Some(error) = outcome.first_skip {
        message.push_str(&format!(" Skipped {}. {error}", outcome.skipped));
        if outcome.connection_skips > 0 {
            message.push_str(&format!(" Connection-related skips: {}.", outcome.connection_skips));
        }
    }
    if let Some(error) = outcome.stopped {
        message.push_str(&format!(" {error}"));
    }
    notify(Event::Complete(message));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_failures_do_not_stop_remaining_videos() {
        let mut outcome = Outcome::default();
        assert!(outcome.record(Ok(())));
        assert!(outcome.record(Err(JobError::IpChallenge)));
        assert!(outcome.record(Err(JobError::RateLimit)));
        assert!(outcome.record(Err(JobError::Forbidden)));
        assert!(outcome.record(Err(JobError::Network)));
        assert!(outcome.record(Err(JobError::Extractor)));
        assert!(outcome.record(Ok(())));
        assert_eq!(outcome.saved, 2);
        assert_eq!(outcome.skipped, 5);
        assert_eq!(outcome.connection_skips, 4);
        assert_eq!(outcome.first_skip, Some(JobError::IpChallenge));
        assert!(outcome.stopped.is_none());
    }

    #[test]
    fn local_failures_and_cancellation_stop_the_playlist() {
        for error in [
            JobError::Cancelled,
            JobError::MissingTool,
            JobError::Storage,
            JobError::Space,
            JobError::Save,
            JobError::SaveSpace,
            JobError::Destination,
        ] {
            let mut outcome = Outcome::default();
            assert!(outcome.record(Ok(())));
            assert!(!outcome.record(Err(error)));
            assert_eq!(outcome.saved, 1);
            assert_eq!(outcome.skipped, 0);
            assert!(outcome.stopped.is_some());
        }
    }

    #[test]
    fn cooldown_is_bounded_and_cancelable() {
        assert_eq!(cooldown(&JobError::RateLimit), Duration::from_secs(30));
        assert_eq!(cooldown(&JobError::IpChallenge), Duration::from_secs(30));
        assert_eq!(cooldown(&JobError::Network), Duration::from_secs(2));
        assert_eq!(cooldown(&JobError::Private), Duration::ZERO);
        let cancel = AtomicBool::new(true);
        wait_before_next(Duration::from_secs(30), &cancel);
    }
}
