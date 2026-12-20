use std::time::{Duration, Instant};

use egui_kittest::{Harness, kittest::Queryable};

/// How long the open may take before it counts as hung. Windows CI renders on Direct3D 12's
/// software adapter, where the open has taken more than a minute.
const OPEN_GUARD: Duration = Duration::from_secs(if cfg!(windows) { 600 } else { 60 });

/// Drives the frame that starts the open, then waits for the worker's window to close.
pub fn settle<T>(app: &mut Harness<'_, T>) {
    let started = Instant::now();
    app.run_steps(3);
    while app.query_by_label("Checking STEP file…").is_some() {
        assert!(started.elapsed() < OPEN_GUARD, "STEP open worker did not answer");
        std::thread::sleep(Duration::from_millis(1));
        app.run_steps(1);
    }
    app.run_steps(3);
}
