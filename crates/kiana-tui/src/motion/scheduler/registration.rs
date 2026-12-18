//! Animation registration, cancellation, sampling and visibility.

use super::*;

impl MotionScheduler {
    /// Register an event-driven animation using the default [`MotionRegion`] for `spec.kind`.
    ///
    /// Returns an RAII [`AnimationHandle`] that cancels and unregisters the animation on drop.
    pub fn start(&self, spec: AnimationSpec) -> AnimationHandle {
        self.start_in_region(spec, MotionRegion::default_for(spec.kind))
    }

    /// Register an event-driven animation associated with a specific [`MotionRegion`].
    pub fn start_in_region(&self, spec: AnimationSpec, region: MotionRegion) -> AnimationHandle {
        let mut inner = self.inner.borrow_mut();
        let id = inner.next_id;
        inner.next_id = inner.next_id.wrapping_add(1).max(1);
        let now_ms = inner.clock.now_ms();
        let paused_at_ms = (!inner.visible).then_some(now_ms);
        inner.entries.insert(
            id,
            AnimationEntry {
                id,
                spec,
                region,
                started_at_ms: now_ms,
                last_tick_ms: Some(now_ms),
                visible: true,
                paused_at_ms,
            },
        );
        inner.mark_dirty(region);
        AnimationHandle {
            id,
            repeat: spec.repeat,
            detached: false,
            scheduler: Rc::downgrade(&self.inner),
        }
    }

    /// Register an event-driven animation associated with a rectangular [`DirtyArea`].
    pub fn start_with_area(&self, spec: AnimationSpec, area: DirtyArea) -> AnimationHandle {
        self.start_in_region(spec, MotionRegion::Rect(area))
    }

    /// Convenience helper to start one of the 6 canonical Radiance animations with its default spec.
    pub fn trigger(&self, kind: AnimationKind) -> AnimationHandle {
        self.start(kind.default_spec())
    }

    /// Fire-and-forget a finite [`AnimationRepeat::Once`] animation that auto-unregisters upon
    /// expiry. Returns `None` if `spec.repeat` is [`AnimationRepeat::WhileAlive`] so repeating
    /// animations can never leak without an RAII owner.
    pub fn trigger_once(&self, spec: AnimationSpec) -> Option<AnimationId> {
        match spec.repeat {
            AnimationRepeat::Once { .. } => self.start(spec).detach(),
            AnimationRepeat::WhileAlive { .. } => None,
        }
    }

    /// Explicitly cancel an animation by ID. Returns `true` if a live entry was removed.
    pub fn cancel(&self, id: AnimationId) -> bool {
        self.inner.borrow_mut().cancel(id)
    }

    /// Sample any live animation by ID without mutating scheduler state.
    pub fn sample(&self, id: AnimationId) -> Option<MotionSample> {
        let inner = self.inner.borrow();
        let entry = inner.entries.get(&id)?;
        let intensity = inner.effective_intensity();
        Some(entry.sample_at(inner.clock.now_ms(), intensity))
    }

    /// Global visibility pause: when `visible == false` (terminal unfocused, occluded alt-screen,
    /// or suspended SIGTSTP), suspends all wakeups and freezes phase cleanly until resumed.
    pub fn set_visible(&self, visible: bool) {
        let mut inner = self.inner.borrow_mut();
        if inner.visible == visible {
            return;
        }
        inner.visible = visible;
        let now_ms = inner.clock.now_ms();
        let ids: Vec<AnimationId> = inner.entries.keys().copied().collect();
        for id in ids {
            inner.sync_entry_visibility(id, now_ms);
        }
    }

    /// Returns whether global scheduler visibility is enabled.
    pub fn is_visible(&self) -> bool {
        self.inner.borrow().visible
    }

    /// Per-animation visibility gating: pauses a specific animation when its pane or row is hidden
    /// so hidden components emit zero redraws. Returns `false` if `id` is not active.
    pub fn set_animation_visible(&self, id: AnimationId, visible: bool) -> bool {
        let mut inner = self.inner.borrow_mut();
        let now_ms = inner.clock.now_ms();
        if let Some(entry) = inner.entries.get_mut(&id) {
            if entry.visible == visible {
                return true;
            }
            entry.visible = visible;
        } else {
            return false;
        }
        inner.sync_entry_visibility(id, now_ms);
        true
    }

    /// Query per-animation visibility flag (`None` if `id` is not active).
    pub fn is_animation_visible(&self, id: AnimationId) -> Option<bool> {
        self.inner.borrow().entries.get(&id).map(|e| e.visible)
    }

    /// Update the [`MotionRegion`] for an active animation.
    pub fn set_region(&self, id: AnimationId, region: MotionRegion) -> bool {
        let mut inner = self.inner.borrow_mut();
        if let Some(entry) = inner.entries.get_mut(&id) {
            entry.region = region;
            true
        } else {
            false
        }
    }
}
