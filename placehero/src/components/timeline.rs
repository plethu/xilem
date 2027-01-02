// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::sync::atomic::{AtomicU64, Ordering};

use megalodon::entities::Status;
use megalodon::error::Error;
use xilem::WidgetView;
use xilem::core::one_of::{OneOf, OneOf4};
use xilem::core::views::fork;
use xilem::masonry::core::ArcStr;
use xilem::masonry::layout::AsUnit;
use xilem::palette::css;
use xilem::style::{Padding, Style, TextAlign};
use xilem::views::{
    MainAxisAlignment, flex_col, flex_row, prose, request, sized_box, spinner, text_button,
    virtual_scroll,
};

use super::base_status;
use crate::actions::Navigation;
use crate::background::TIMELINE_CONT_R;

const BUFFER: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct TimelineId(u64);

impl TimelineId {
    pub(crate) fn next() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Self(NEXT_ID.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct TimelineContinuationRequest {
    pub(crate) timeline: TimelineId,
    /// The id of the user whose timeline is being loaded
    pub(crate) user_id: String,
    /// The "max id" to send with the request.
    pub(crate) max_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageLoad {
    Ready,
    Pending,
    Failed,
    End,
}

/// The state needed to load and display a single timeline (i.e. a sequence of unrelated posts)
pub(crate) struct Timeline {
    /// The currently loaded statuses in the timeline.
    pub(crate) statuses: Vec<Status>,
    id: TimelineId,
    page_load: PageLoad,
    // We can't cache here due to Avatars not being cache busting ready.
    // /// Cached views for each status, as their input won't change.
    // pub(crate) cached_statuses: HashMap<i64, Arc<AnyWidgetView<Timeline, Navigation>>>,
    // TODO: Generalise to e.g. the explore page.
    pub(crate) user_id: ArcStr,
}

impl Timeline {
    pub(crate) fn new(user_id: impl Into<ArcStr>) -> Self {
        Self {
            id: TimelineId::next(),
            statuses: Vec::new(),
            user_id: user_id.into(),
            page_load: PageLoad::Ready,
        }
    }

    pub(crate) fn is_waiting_for(&self, id: TimelineId) -> bool {
        self.id == id && self.page_load == PageLoad::Pending
    }

    pub(crate) fn finish_page(&mut self, id: TimelineId, result: Result<Vec<Status>, Error>) {
        if !self.is_waiting_for(id) {
            return;
        }

        self.page_load = match result {
            Ok(statuses) if statuses.is_empty() => PageLoad::End,
            Ok(statuses) => {
                self.statuses.extend(statuses);
                PageLoad::Ready
            }
            Err(error) => {
                tracing::warn!("Could not load timeline page: {error}");
                PageLoad::Failed
            }
        };
    }

    fn request_page(&mut self, idx: usize) -> Option<TimelineContinuationRequest> {
        if self.page_load != PageLoad::Ready || idx + BUFFER < self.statuses.len() {
            return None;
        }
        self.page_load = PageLoad::Pending;
        Some(TimelineContinuationRequest {
            timeline: self.id,
            user_id: self.user_id.to_string(),
            max_id: self.statuses.last().map(|status| status.id.clone()),
        })
    }

    fn retry_page(&mut self) {
        if self.page_load == PageLoad::Failed {
            self.page_load = PageLoad::Ready;
        }
    }

    pub(crate) fn view(&mut self) -> impl WidgetView<Self, Navigation> + use<> {
        virtual_scroll(
            // Show the statuses which have been loaded
            // We currently never unload previous statuses (note that the widgets but not the remainder are)
            // +1 to allow room for the spinner.
            // Note that we also launch the very first initial request from the spinner
            self.statuses.len() + 1,
            |timeline: &mut Self, idx| {
                let request = timeline
                    .request_page(idx)
                    .map(|key| request(TIMELINE_CONT_R, key));
                let row = if idx == timeline.statuses.len() {
                    match timeline.page_load {
                        PageLoad::End => {
                            OneOf4::A(prose("End of timeline.").text_alignment(TextAlign::Center))
                        }
                        PageLoad::Failed => OneOf::D(
                            flex_row(text_button(
                                "Retry loading timeline",
                                |timeline: &mut Self| {
                                    timeline.retry_page();
                                    Navigation::None
                                },
                            ))
                            .main_axis_alignment(MainAxisAlignment::Center)
                            .padding(Padding::from_vh(5.px(), 4.px())),
                        ),
                        PageLoad::Ready | PageLoad::Pending => OneOf::B(
                            flex_row(spinner().dims(50.px()))
                                .main_axis_alignment(MainAxisAlignment::Center),
                        ),
                    }
                } else {
                    // We would like to cache the status, but this is currently not supported due to `Avatars`
                    // (and everything environment-system) not being properly rebuild aware.
                    // This is planned, but the infra isn't in place yet.
                    // match timeline.cached_statuses.entry(idx) {
                    //     hash_map::Entry::Occupied(occupied_entry) => occupied_entry.get().clone(),
                    //     hash_map::Entry::Vacant(vacant_entry) => vacant_entry
                    //         .insert(Arc::new(timeline_status(&timeline.statuses[local_idx])))
                    //         .clone(),
                    // }
                    OneOf::C(timeline_status(&timeline.statuses[idx]))
                };
                fork(row, request)
            },
        )
    }
}

/// The component for a single status in a [`Timeline`].
///
/// These statuses are currently not currently rendered with a reply indicator, media, etc.
/// This is planned. Reblogged statuses are also not currently handled correctly.
///
/// They are rendered with a surrounding padded box.
// TODO: Work out how much of this component can be reused in a reply timeline.
// I think you want the same thing, but without the box, and without any "this is a reply" indicator.
// It also wouldn't need to handle reblogs (the API doesn't provide any way to make a reply status which is a reblog).
// N.b. API wise, there's no reason that you can't reply to a "reblog" status. TODO: Confirm this
pub(crate) fn timeline_status(status: &Status) -> impl WidgetView<Timeline, Navigation> + use<> {
    let (info_line, primary_status) = if let Some(reblog) = status.reblog.as_ref() {
        (
            Some(prose(format!("🔄 {} boosted", status.account.display_name))),
            &**reblog,
        )
    } else {
        (None, status)
    };
    // Use a wrapping sized box for margin
    sized_box(
        sized_box(flex_col((info_line, base_status(primary_status))))
            .border(css::WHITE, 2.px())
            .padding(10.px())
            .corner_radius(5.px()),
    )
    .padding(Padding::from_vh(5.px(), 4.px()))
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::{PageLoad, Timeline};

    #[test]
    fn replies_for_a_previous_visit_do_not_change_the_current_timeline() {
        let first_a = Timeline::new("A").request_page(0).unwrap();
        let b = Timeline::new("B").request_page(0).unwrap();
        let mut second_a = Timeline::new("A");
        let current = second_a.request_page(0).unwrap();
        assert_eq!(first_a.user_id, current.user_id);
        assert_eq!(first_a.max_id, current.max_id);

        second_a.finish_page(first_a.timeline, Ok(Vec::new()));
        second_a.finish_page(b.timeline, Err(io::Error::other("offline").into()));
        assert!(second_a.is_waiting_for(current.timeline));
        assert!(second_a.request_page(0).is_none());

        second_a.finish_page(current.timeline, Ok(Vec::new()));
        assert_eq!(second_a.page_load, PageLoad::End);
    }

    #[test]
    fn a_failed_page_waits_for_explicit_retry() {
        let mut timeline = Timeline::new("A");
        let initial = timeline.request_page(0).unwrap();
        timeline.finish_page(initial.timeline, Err(io::Error::other("offline").into()));
        assert_eq!(timeline.page_load, PageLoad::Failed);
        assert!(timeline.request_page(0).is_none());

        timeline.retry_page();
        assert_eq!(timeline.request_page(0), Some(initial));
    }
}
