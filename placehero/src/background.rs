// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::collections::VecDeque;
use std::sync::Arc;

use megalodon::Megalodon;
use megalodon::entities::Status;
use megalodon::error::Error;
use megalodon::megalodon::GetAccountStatusesInputOptions;
use xilem::tokio::runtime::Runtime;
use xilem::tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use xilem::{BackgroundCtx, BackgroundProxy, GlobalMessage, Symbol};

use crate::components::{TimelineContinuationRequest, TimelineId};
use crate::{MainState, Placehero};

struct TimelineReply {
    timeline: TimelineId,
    statuses: Result<Vec<Status>, Error>,
}

impl TimelineReply {
    fn send(self, sender: &UnboundedSender<Self>, wake: impl FnOnce()) {
        if sender.send(self).is_ok() {
            wake();
        }
    }
}

pub(crate) struct BackgroundDriver {
    runtime: Arc<Runtime>,
    snd_timeline_statuses: UnboundedSender<TimelineReply>,
    rcv_timeline_statuses: UnboundedReceiver<TimelineReply>,
}

pub(crate) const TIMELINE_CONT_R: Symbol<TimelineContinuationRequest> =
    Symbol::new("timeline-cont-request");

impl BackgroundDriver {
    pub(crate) fn new(runtime: Arc<Runtime>) -> Self {
        let (snd_timeline_statuses, rcv_timeline_statuses) =
            xilem::tokio::sync::mpsc::unbounded_channel();
        Self {
            runtime,
            snd_timeline_statuses,
            rcv_timeline_statuses,
        }
    }

    pub(crate) fn process_messages(
        &mut self,
        ctx: &mut BackgroundCtx<'_>,
        queue: VecDeque<GlobalMessage>,
        state: &mut MainState,
    ) {
        let MainState::Old(state) = state else {
            return;
        };

        for message in queue {
            match message {
                GlobalMessage::NewRequest(mut req) => {
                    if let Some(req) = TIMELINE_CONT_R.try_take(&mut req)
                        && state
                            .timeline
                            .as_ref()
                            .is_some_and(|timeline| timeline.is_waiting_for(req.timeline))
                    {
                        self.timeline_cont_request(ctx.proxy(), state, req);
                    }
                }
                GlobalMessage::RequestCanceled(_) => (),
                _ => (),
            }
        }

        if ctx.is_background_wake() {
            while let Ok(reply) = self.rcv_timeline_statuses.try_recv() {
                if let Some(timeline) = &mut state.timeline {
                    timeline.finish_page(reply.timeline, reply.statuses);
                }
            }
        }
    }

    fn timeline_cont_request(
        &mut self,
        proxy: BackgroundProxy,
        state: &Placehero,
        req: TimelineContinuationRequest,
    ) {
        let mastodon = state.mastodon.clone();
        let snd_timeline_statuses = self.snd_timeline_statuses.clone();
        self.runtime.spawn(async move {
            let result = mastodon
                .get_account_statuses(
                    req.user_id,
                    Some(&GetAccountStatusesInputOptions {
                        max_id: req.max_id,
                        exclude_reblogs: Some(false),
                        exclude_replies: Some(true),
                        ..Default::default()
                    }),
                )
                .await
                .map(|response| response.json);
            TimelineReply {
                timeline: req.timeline,
                statuses: result,
            }
            .send(&snd_timeline_statuses, || {
                let _ = proxy.wake();
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{TimelineId, TimelineReply};

    #[test]
    fn a_reply_after_shutdown_does_not_wake_the_event_loop() {
        let (sender, receiver) = xilem::tokio::sync::mpsc::unbounded_channel();
        drop(receiver);

        TimelineReply {
            timeline: TimelineId::next(),
            statuses: Ok(Vec::new()),
        }
        .send(&sender, || panic!("the receiver has shut down"));
    }
}
