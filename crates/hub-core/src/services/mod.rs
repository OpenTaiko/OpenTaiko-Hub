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
