// SPDX-License-Identifier: GPL-3.0-or-later
//! [`FullVoiceFx`]: the full engine's voice-effect renders (WP-2E.07).
//!
//! A clip with an effect (`audio.voice_effect`) plays a render of its source range, made once by
//! a job and kept in `<cache>/voicefx` (`cutweave_audio::voicefx`). This service is what makes
//! sure the render gets made without anyone pressing play:
//!
//! * **When.** After every document change (and when a document is attached) the document
//!   watcher calls [`FullVoiceFx::reconcile`], which looks at the clips the mixer plays, finds
//!   those whose render is missing and queues one job for each distinct render (two clips with
//!   the same range and effect share it; a clip whose parameters change asks for a new one and
//!   leaves the others alone).
//! * **The job.** A [`JobKind::Analysis`] job labelled `voicefx`, under the decode budget like
//!   the other jobs that decode media into derived data (thumbnails, loudness). It is not a
//!   proxy (nothing replaces the media in the preview) and has no media id, so the media bin
//!   does not show the asset as being analysed. It decodes the range, runs the effect (about a
//!   second per minute for the slowest) and writes the WAV. Nothing of it runs in the audio
//!   callback.
//! * **While it is pending** the clip plays the original and `audio.voice_effects` carries the
//!   clips waiting, which the editor shows as "preparing the effect". When the render is in the
//!   cache the mixer is told to reopen its sources, so the clip switches to the effect.
//! * **Export** does not wait for any of this: its sources render a missing effect inline and
//!   play the same file (`DecoderSources::with_voicefx`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use cutweave_audio::voicefx::{Pending, VoiceFxCache, render_range};
use cutweave_jobs::{JobError, JobKind, JobSpec};
use cutweave_model::{ItemId, Project};

use super::audio::{AudioFeed, LivePcm};
use crate::subsystems::{EngineLink, SubsystemEvents, VOICE_EFFECTS_EVENT};

/// The renders being made, and the clips waiting for them.
#[derive(Default)]
struct State {
    /// Cache keys of the jobs queued or running.
    queued: HashSet<String>,
    /// The clips waiting for a render, by the key of the render.
    waiting: HashMap<String, Vec<ItemId>>,
    /// What the last `audio.voice_effects` said.
    announced: Vec<ItemId>,
}

/// Queues and tracks the voice-effect renders of the open document (see the module docs).
pub(crate) struct FullVoiceFx {
    cache: VoiceFxCache,
    link: EngineLink,
    events: SubsystemEvents,
    pcm: Arc<LivePcm>,
    state: Mutex<State>,
}

impl FullVoiceFx {
    pub(crate) fn new(
        cache: VoiceFxCache,
        link: EngineLink,
        events: SubsystemEvents,
        pcm: Arc<LivePcm>,
    ) -> FullVoiceFx {
        FullVoiceFx {
            cache,
            link,
            events,
            pcm,
            state: Mutex::new(State::default()),
        }
    }

    /// The cache the renders go to.
    pub(crate) fn cache(&self) -> &VoiceFxCache {
        &self.cache
    }

    /// Queues the renders the mixer's clips in `doc` are missing, and announces which clips wait.
    pub(crate) fn reconcile(self: &Arc<Self>, doc: &Project, feed: &Arc<AudioFeed>) {
        let Some(sources) = self.pcm.voicefx() else {
            return;
        };
        let mut wanted: HashMap<String, (Pending, Vec<ItemId>)> = HashMap::new();
        for request in feed.effect_requests(doc) {
            if let Some(pending) = sources.pending(&request) {
                let item = pending.item;
                wanted
                    .entry(pending.key.text())
                    .or_insert_with(|| (pending, Vec::new()))
                    .1
                    .push(item);
            }
        }
        let mut to_queue = Vec::new();
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.waiting = wanted
                .iter()
                .map(|(key, (_, items))| (key.clone(), items.clone()))
                .collect();
            for (key, (pending, _)) in wanted {
                if state.queued.insert(key.clone()) {
                    to_queue.push((key, pending));
                }
            }
            self.announce(&mut state);
        }
        for (key, pending) in to_queue {
            self.queue(key, pending, Arc::clone(feed));
        }
    }

    #[allow(clippy::needless_pass_by_value)]
    fn queue(self: &Arc<Self>, key: String, pending: Pending, feed: Arc<AudioFeed>) {
        let Some(jobs) = self.link.jobs() else {
            self.finish(&key, &feed, false);
            return;
        };
        let (this, done_key) = (Arc::clone(self), key.clone());
        let pcm = Arc::clone(&self.pcm);
        let cache = self.cache.clone();
        let spec = JobSpec::new(JobKind::Analysis, "voicefx");
        jobs.submit(spec, move |job| {
            job.check()?;
            job.progress(0.0, Some("voicefx"));
            let rendered = render_range(&*pcm.decoding(), &cache, &pending);
            match rendered {
                Ok(_) => {
                    job.progress(1.0, Some("voicefx"));
                    this.finish(&done_key, &feed, true);
                    Ok(())
                }
                Err(e) => {
                    tracing::warn!(error = %e, "a voice effect could not be rendered");
                    this.finish(&done_key, &feed, false);
                    Err(JobError::failed(e.to_string()))
                }
            }
        });
    }

    /// A job ended: the clips stop waiting for it and, when its render exists, the mixer
    /// reopens its sources on it.
    fn finish(&self, key: &str, feed: &AudioFeed, rendered: bool) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.queued.remove(key);
            state.waiting.remove(key);
            self.announce(&mut state);
        }
        if rendered {
            feed.refresh();
        }
    }

    /// Publishes the waiting clips when they changed.
    fn announce(&self, state: &mut State) {
        let mut items: Vec<ItemId> = state.waiting.values().flatten().copied().collect();
        items.sort_unstable();
        items.dedup();
        if items != state.announced {
            self.events
                .publish(VOICE_EFFECTS_EVENT, serde_json::json!({ "pending": items }));
            state.announced = items;
        }
    }
}
