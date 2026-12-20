use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

/// One shared counter for local writes and concurrent peer transfers.
#[derive(Default)]
pub struct Activity {
    running: AtomicUsize,
    started: AtomicBool,
}

pub struct Operation(Arc<Activity>);

impl Activity {
    pub fn begin(self: &Arc<Self>) -> Operation {
        self.running.fetch_add(1, Ordering::Relaxed);
        self.started.store(true, Ordering::Release);
        Operation(self.clone())
    }

    // Keep transfers shorter than one UI tick visible, even after the guard drops.
    pub fn take_active(&self) -> bool {
        self.started.swap(false, Ordering::Acquire) || self.running.load(Ordering::Relaxed) != 0
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::Relaxed);
    }
}

#[test]
fn activity_includes_brief_and_overlapping_operations() {
    let activity = Arc::new(Activity::default());
    assert!(!activity.take_active());
    drop(activity.begin());
    assert!(activity.take_active());
    assert!(!activity.take_active());
    let first = activity.begin();
    let second = activity.begin();
    assert!(activity.take_active());
    drop(first);
    assert!(activity.take_active());
    drop(second);
    assert!(!activity.take_active());
}
