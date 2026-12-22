//! Services built on the core modules.

pub mod artists;
pub mod assets;
pub mod hof;
pub mod indev;
pub mod install;
pub mod saves;
pub mod soundtrack;

/// Progress of one item, 0 to 100.
pub type PercentFn = std::sync::Arc<dyn Fn(f64) + Send + Sync>;

/// `done` as a percentage of `expected`; 0 while that is unknown.
fn percent_of(done: f64, expected: f64) -> f64 {
    if expected <= 0.0 {
        return 0.0;
    }
    (100.0 * done / expected).clamp(0.0, 100.0)
}

/// Bytes of the megabytes the catalogs give.
const MEGABYTE: f64 = 1024.0 * 1024.0;
