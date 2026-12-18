//! Frame deadlines, renderer backpressure and dirty regions.

use super::*;

impl MotionScheduler {
    /// Backpressure hook called by renderer after flushing a frame.
    ///
    /// Records actual terminal write duration (`write_ms`). If EWMA `write_ms > 12ms` for 2
    /// consecutive frames, effective cadence temporarily halves (min 4 FPS) until 3 consecutive
    /// frames flush `< 8ms`. Because phase is evaluated analytically from wall clock, late frames
    /// drop intermediate ticks cleanly without queueing or drifting.
    pub fn record_frame_flush(&self, write_ms: f64) {
        self.inner.borrow_mut().backpressure.record_flush(write_ms);
    }

    /// Explicitly notify the scheduler of output backpressure, immediately activating cadence
    /// backoff so stale frames drop instead of blocking input/IME.
    pub fn notify_backpressure(&self) {
        self.inner.borrow_mut().backpressure.force_backpressure();
    }

    /// Clear manual or measured backpressure backoff immediately.
    pub fn clear_backpressure(&self) {
        self.inner.borrow_mut().backpressure.clear();
    }

    /// Returns `true` while backpressure cadence backoff is currently engaged.
    pub fn is_backpressured(&self) -> bool {
        self.inner.borrow().backpressure.backed_off
    }

    /// Cumulative count of intermediate frames dropped due to late ticks / backpressure.
    pub fn dropped_frames(&self) -> u64 {
        self.inner.borrow().dropped_frames
    }

    /// Retire completed `Once` animations and report whether a redraw is due at `clock.now_ms()`.
    ///
    /// Multiple due animations or elapsed intervals coalesce into a single tick return, advancing
    /// `last_tick_ms` directly to the current clock so expired intermediate frames are dropped
    /// rather than queued as a burst.
    pub fn tick(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        let now_ms = inner.clock.now_ms();
        let budget = inner.budget();

        if !inner.visible || inner.entries.is_empty() {
            return false;
        }

        // In Static mode, still silently retire expired `Once` animations so entries never leak,
        // while emitting zero animated redraw ticks.
        if !budget.effective_intensity.is_animated() {
            let expired: Vec<AnimationId> = inner
                .entries
                .values()
                .filter(|entry| {
                    entry.visible && entry.expiry_ms().is_some_and(|expiry| now_ms >= expiry)
                })
                .map(|entry| entry.id)
                .collect();
            for id in expired {
                inner.entries.shift_remove(&id);
            }
            return false;
        }

        let mut redraw_due = false;
        let mut to_remove: Vec<(AnimationId, MotionRegion)> = Vec::new();
        let mut regions_to_dirty: Vec<MotionRegion> = Vec::new();
        let mut dropped_this_tick: u64 = 0;

        let ids: Vec<AnimationId> = inner.entries.keys().copied().collect();
        for id in ids {
            let Some(entry) = inner.entries.get(&id) else {
                continue;
            };
            if !entry.visible {
                continue;
            }

            let expired = entry.expiry_ms().is_some_and(|expiry| now_ms >= expiry);
            let interval = inner.entry_interval_ms(&entry.spec, &budget);

            if expired {
                // If an animation was eligible to animate, count dropped intermediate ticks and
                // request one final settle frame.
                if let Some(interval_ms) = interval
                    && let Some(last) = entry.last_tick_ms
                {
                    let expiry = entry.expiry_ms().unwrap_or(now_ms);
                    let span = (expiry - last).max(0.0);
                    let steps = (span / interval_ms).floor() as u64;
                    if steps > 1 {
                        dropped_this_tick = dropped_this_tick.saturating_add(steps - 1);
                    }
                    redraw_due = true;
                }
                to_remove.push((id, entry.region));
                continue;
            }

            let Some(interval_ms) = interval else {
                // Below `min_intensity`: renders static phase 0.0 and emits no ticks.
                continue;
            };

            let due = match entry.last_tick_ms {
                None => true,
                Some(last) => now_ms >= last + interval_ms,
            };

            if due {
                if let Some(last) = entry.last_tick_ms {
                    let elapsed = (now_ms - last).max(0.0);
                    let steps = (elapsed / interval_ms).floor() as u64;
                    if steps > 1 {
                        dropped_this_tick = dropped_this_tick.saturating_add(steps - 1);
                    }
                }
                let region = entry.region;
                if let Some(entry_mut) = inner.entries.get_mut(&id) {
                    // Advance directly to wall clock so stale frames are dropped rather than queued.
                    entry_mut.last_tick_ms = Some(now_ms);
                }
                regions_to_dirty.push(region);
                redraw_due = true;
            }
        }

        inner.dropped_frames = inner.dropped_frames.saturating_add(dropped_this_tick);

        for (id, region) in to_remove {
            inner.entries.shift_remove(&id);
            if redraw_due {
                inner.mark_dirty(region);
            }
        }
        for region in regions_to_dirty {
            inner.mark_dirty(region);
        }

        redraw_due
    }

    /// Earliest next wakeup timestamp (in ms relative to [`MotionClock`]), or `None` when idle,
    /// paused (`!visible`), all active animations are hidden, or in `Static` intensity.
    pub fn next_deadline_ms(&self) -> Option<f64> {
        let inner = self.inner.borrow();
        if !inner.visible || inner.entries.is_empty() {
            return None;
        }
        let budget = inner.budget();
        if !budget.effective_intensity.is_animated() {
            return None;
        }
        let now_ms = inner.clock.now_ms();
        let mut earliest: Option<f64> = None;
        for entry in inner.entries.values() {
            if let Some(deadline) = inner.entry_deadline_ms(entry, now_ms, &budget) {
                earliest = Some(match earliest {
                    Some(prev) => prev.min(deadline),
                    None => deadline,
                });
            }
        }
        earliest
    }

    /// Relative [`Duration`] until the earliest next animation wakeup, or `None` when idle,
    /// paused, hidden, or `Static`. Returns `Some(Duration::ZERO)` if a tick is already due.
    pub fn next_deadline(&self) -> Option<Duration> {
        let deadline_ms = self.next_deadline_ms()?;
        let now_ms = self.inner.borrow().clock.now_ms();
        let remaining_ms = (deadline_ms - now_ms).max(0.0);
        Some(Duration::from_secs_f64(remaining_ms / 1000.0))
    }

    /// Number of currently live registered animations (including temporarily hidden ones).
    pub fn active_count(&self) -> usize {
        self.inner.borrow().entries.len()
    }

    /// Number of currently live AND visible animations.
    pub fn visible_active_count(&self) -> usize {
        let inner = self.inner.borrow();
        if !inner.visible {
            return 0;
        }
        inner.entries.values().filter(|e| e.visible).count()
    }

    /// Returns `true` if at least one dirty region is pending consumption.
    pub fn has_dirty(&self) -> bool {
        !self.inner.borrow().dirty_regions.is_empty()
    }

    /// Peek coalesced dirty regions without clearing them.
    pub fn dirty_regions(&self) -> Vec<MotionRegion> {
        self.inner.borrow().dirty_regions.clone()
    }

    /// Drain and return coalesced dirty regions since the last render.
    pub fn take_dirty_regions(&self) -> Vec<MotionRegion> {
        std::mem::take(&mut self.inner.borrow_mut().dirty_regions)
    }

    /// Drain all pending [`MotionRegion::Rect`] dirty entries into a single coalesced bounding
    /// [`DirtyArea`]. Non-rect logical regions remain untouched.
    pub fn take_dirty_area(&self) -> Option<DirtyArea> {
        let mut inner = self.inner.borrow_mut();
        let mut union: Option<DirtyArea> = None;
        inner.dirty_regions.retain(|region| match region {
            MotionRegion::Rect(area) => {
                union = Some(match union {
                    Some(acc) => acc.union(*area),
                    None => *area,
                });
                false
            }
            _ => true,
        });
        union.filter(|area| !area.is_empty())
    }
}
