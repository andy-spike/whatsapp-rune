use std::sync::Arc;

pub type WakeFn = Arc<dyn Fn() + Send + Sync>;
