use std::sync::Arc;
use std::time::Duration;

use super::*;

struct NoAnimationExpected;

impl Timer for NoAnimationExpected {
    fn set(&mut self, _: u64, _: Box<dyn FnOnce()>) {
        panic!("a static loader scheduled an animation");
    }

    fn cancel(&mut self) {}
}

fn loader() -> Loader {
    let identity: StyleFn = Arc::new(str::to_owned);
    Loader::new(None, Arc::clone(&identity), identity, "msg", None)
}

fn frames(values: &[&str]) -> Option<LoaderIndicatorOptions> {
    Some(LoaderIndicatorOptions {
        frames: Some(values.iter().map(|value| (*value).to_owned()).collect()),
        interval_ms: None,
    })
}

#[test]
fn a_single_frame_does_not_schedule_a_timer() {
    let mut loader = loader();
    loader.set_indicator(frames(&["*"]));
    loader.set_timer(Box::new(NoAnimationExpected));
    assert_eq!(loader.render(20)[1].trim(), "* msg");
}

#[test]
fn reduced_motion_displays_a_static_frame_without_scheduling() {
    let mut loader = loader();
    loader.reduce_motion = true;
    loader.set_indicator(None);
    loader.set_timer(Box::new(NoAnimationExpected));
    assert_eq!(loader.render(20)[1].trim(), "◌ msg");
    assert!(!loader.tick(Instant::now() + Duration::from_secs(5)));

    loader.set_indicator(frames(&["A", "B"]));
    assert_eq!(loader.render(20)[1].trim(), "A msg");
}
