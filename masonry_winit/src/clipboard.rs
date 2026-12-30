// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};
use std::thread;

use copypasta::ClipboardProvider;
use masonry_core::app::ClipboardRequest;
use tracing::warn;
use winit::event_loop::OwnedDisplayHandle;

use crate::{EventLoopProxy, MasonryUserEvent, WindowId};

type OpenClipboard = Result<Box<dyn ClipboardProvider>, Box<dyn std::error::Error + Send + Sync>>;

const QUEUED_JOBS: usize = 8;

enum Job {
    Copy(String),
    Paste,
}

pub(crate) struct Clipboard {
    // Dropping the owner discards jobs that have not started, even if a provider call is blocked.
    _alive: Arc<()>,
    jobs: SyncSender<Job>,
    pasted: Receiver<Option<String>>,
    pending_read: Option<(WindowId, ClipboardRequest)>,
}

impl Clipboard {
    pub(crate) fn open(display: OwnedDisplayHandle, proxy: EventLoopProxy) -> Option<Self> {
        Self::start(
            move || connect(display),
            move || {
                let _ = proxy.send_event(MasonryUserEvent::ClipboardReady);
            },
        )
    }

    fn start(
        open: impl FnOnce() -> OpenClipboard + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> Option<Self> {
        let (jobs, waiting) = sync_channel(QUEUED_JOBS);
        let (reply, pasted) = channel();
        let alive = Arc::new(());
        let owner = Arc::downgrade(&alive);
        let started = thread::Builder::new()
            .name("masonry-clipboard".into())
            .spawn(move || {
                let mut clipboard = with_autorelease_pool(open).ok();
                if clipboard.is_none() {
                    warn!("Unable to initialize clipboard");
                }
                for job in waiting {
                    if owner.upgrade().is_none() {
                        break;
                    }
                    match job {
                        Job::Copy(text) => {
                            if let Some(clipboard) = &mut clipboard
                                && with_autorelease_pool(|| clipboard.set_contents(text)).is_err()
                            {
                                warn!("Unable to write clipboard contents");
                            }
                        }
                        Job::Paste => {
                            let text = clipboard.as_mut().and_then(|clipboard| {
                                clipboard
                                    .get_contents()
                                    .map_err(|_| {
                                        warn!("Unable to read clipboard contents");
                                    })
                                    .ok()
                            });
                            if reply.send(text).is_err() {
                                break;
                            }
                            wake();
                        }
                    }
                }
            });
        if let Err(error) = started {
            warn!(%error, "Unable to start clipboard worker");
            return None;
        }
        Some(Self {
            jobs,
            pasted,
            pending_read: None,
            _alive: alive,
        })
    }

    pub(crate) fn copy(&self, text: String) {
        self.submit(Job::Copy(text));
    }

    pub(crate) fn paste(&mut self, window: WindowId, request: ClipboardRequest) -> bool {
        if self.pending_read.is_some() || !self.submit(Job::Paste) {
            return false;
        }
        self.pending_read = Some((window, request));
        true
    }

    pub(crate) fn pending_read(&self) -> Option<(WindowId, ClipboardRequest)> {
        self.pending_read
    }

    pub(crate) fn take_reply(&mut self) -> Option<(WindowId, ClipboardRequest, Option<String>)> {
        let text = self.pasted.try_recv().ok()?;
        let (window, request) = self.pending_read.take()?;
        Some((window, request, text))
    }

    fn submit(&self, job: Job) -> bool {
        if self.jobs.try_send(job).is_err() {
            warn!("Clipboard worker unavailable or queue full");
            return false;
        }
        true
    }
}

// Copypasta supplies a pool for macOS reads. Initialization and writes also
// need a pool when called from a Rust worker thread.
#[cfg(target_os = "macos")]
fn with_autorelease_pool<T>(f: impl FnOnce() -> T) -> T {
    objc2::rc::autoreleasepool(|_| f())
}

#[cfg(not(target_os = "macos"))]
fn with_autorelease_pool<T>(f: impl FnOnce() -> T) -> T {
    f()
}

#[cfg(all(
    unix,
    not(any(
        target_os = "macos",
        target_os = "android",
        target_os = "ios",
        target_os = "emscripten"
    ))
))]
fn connect(display: OwnedDisplayHandle) -> OpenClipboard {
    use winit::raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle};

    if matches!(
        display.display_handle()?.as_raw(),
        RawDisplayHandle::Wayland(_)
    ) {
        let (_, clipboard) = copypasta::wayland_clipboard::create_clipboards_from_display(display)?;
        return Ok(Box::new(clipboard));
    }
    Ok(Box::new(copypasta::ClipboardContext::new()?))
}

#[cfg(any(target_os = "macos", windows))]
fn connect(_: OwnedDisplayHandle) -> OpenClipboard {
    Ok(Box::new(copypasta::ClipboardContext::new()?))
}

#[cfg(not(any(
    target_os = "macos",
    windows,
    all(
        unix,
        not(any(target_os = "android", target_os = "ios", target_os = "emscripten"))
    )
)))]
fn connect(_: OwnedDisplayHandle) -> OpenClipboard {
    Err("No native clipboard provider".into())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Sender;
    use std::time::Duration;

    use masonry::core::{TextEvent, Widget};
    use masonry::testing::TestHarness;
    use masonry::theme::default_property_set;
    use masonry::widgets::TextArea;

    use super::*;

    const TEST_TIMEOUT: Duration = Duration::from_secs(5);

    struct FakeClipboard {
        release_first_read: Receiver<()>,
        ready: Sender<()>,
        copies: Sender<String>,
        text: Option<String>,
    }

    impl ClipboardProvider for FakeClipboard {
        fn get_contents(&mut self) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
            if self.text.is_none() {
                self.ready.send(()).unwrap();
                self.release_first_read.recv_timeout(TEST_TIMEOUT)?;
            }
            self.text.take().ok_or_else(|| "No clipboard text".into())
        }

        fn set_contents(
            &mut self,
            text: String,
        ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
            self.copies.send(text.clone())?;
            self.text = Some(text);
            Ok(())
        }
    }

    fn request() -> (WindowId, ClipboardRequest) {
        let mut harness =
            TestHarness::create(default_property_set(), TextArea::new_editable("").prepare());
        harness.focus_on(harness.root_tag());
        harness.process_text_event(TextEvent::PasteRequest);
        (WindowId::next(), harness.pop_clipboard_request().unwrap())
    }

    #[test]
    fn blocked_read_does_not_block_ui_and_copies_queue_in_order() {
        let (ready, reading) = channel();
        let (release, unblock) = channel();
        let (copies, copied) = channel();
        let (wake, woken) = channel();
        let mut clipboard = Clipboard::start(
            move || {
                Ok(Box::new(FakeClipboard {
                    release_first_read: unblock,
                    ready,
                    copies,
                    text: None,
                }))
            },
            move || wake.send(()).unwrap(),
        )
        .unwrap();
        let (window, request) = request();

        assert!(clipboard.paste(window, request));
        reading.recv_timeout(TEST_TIMEOUT).unwrap();
        assert!(clipboard.take_reply().is_none());
        assert!(!clipboard.paste(WindowId::next(), request));
        for i in 0..QUEUED_JOBS {
            clipboard.copy(i.to_string());
        }
        clipboard.copy("overflow".into());
        assert!(copied.try_recv().is_err());

        release.send(()).unwrap();
        woken.recv_timeout(TEST_TIMEOUT).unwrap();
        assert_eq!(clipboard.take_reply(), Some((window, request, None)));
        for i in 0..QUEUED_JOBS {
            assert_eq!(copied.recv_timeout(TEST_TIMEOUT).unwrap(), i.to_string());
        }

        assert!(clipboard.paste(window, request));
        woken.recv_timeout(TEST_TIMEOUT).unwrap();
        assert_eq!(
            clipboard.take_reply(),
            Some((window, request, Some((QUEUED_JOBS - 1).to_string())))
        );
        assert!(copied.try_recv().is_err());
    }

    #[test]
    fn shutdown_drops_queued_copies_while_a_read_is_blocked() {
        let (ready, reading) = channel();
        let (release, unblock) = channel();
        let (copies, copied) = channel();
        let (wake, woken) = channel();
        let mut clipboard = Clipboard::start(
            move || {
                Ok(Box::new(FakeClipboard {
                    release_first_read: unblock,
                    ready,
                    copies,
                    text: None,
                }))
            },
            move || wake.send(()).unwrap(),
        )
        .unwrap();
        let (window, request) = request();

        assert!(clipboard.paste(window, request));
        reading.recv_timeout(TEST_TIMEOUT).unwrap();
        clipboard.copy("dropped on shutdown".into());
        drop(clipboard);
        release.send(()).unwrap();

        assert_eq!(
            copied.recv_timeout(TEST_TIMEOUT),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
        assert_eq!(
            woken.recv_timeout(TEST_TIMEOUT),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn initialization_failure_still_wakes_the_host() {
        let (wake, woken) = channel();
        let mut clipboard =
            Clipboard::start(|| Err("unavailable".into()), move || wake.send(()).unwrap()).unwrap();
        let (window, request) = request();
        assert!(clipboard.paste(window, request));
        woken.recv_timeout(TEST_TIMEOUT).unwrap();
        assert_eq!(clipboard.take_reply(), Some((window, request, None)));
    }
}
