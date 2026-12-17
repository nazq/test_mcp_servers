//! Dynamic resources: counter, timestamp, random.

use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Utc;
use rmcp::model::{Resource, ResourceContents};

/// Counter state for the counter resource.
/// This is shared across all reads and increments on each access.
#[derive(Debug)]
pub struct CounterState {
    counter: AtomicU64,
}

impl CounterState {
    /// Create a new counter starting at 0.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            counter: AtomicU64::new(0),
        }
    }

    /// Increment and get the new value.
    pub fn increment(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::SeqCst) + 1
    }
}

impl Default for CounterState {
    fn default() -> Self {
        Self::new()
    }
}

/// Get the counter dynamic resource.
#[must_use]
pub fn get_counter_resource() -> Resource {
    Resource::new("test://dynamic/counter", "counter")
        .with_title("Incrementing Counter")
        .with_description("A counter that increments on each read")
        .with_mime_type("text/plain")
}

/// Get the counter content with the given value.
#[must_use]
pub fn get_counter_content(value: u64) -> ResourceContents {
    ResourceContents::TextResourceContents {
        uri: "test://dynamic/counter".to_string(),
        mime_type: Some("text/plain".to_string()),
        text: format!("Counter value: {value}"),
        meta: None,
    }
}

/// Get the timestamp dynamic resource.
#[must_use]
pub fn get_timestamp_resource() -> Resource {
    Resource::new("test://dynamic/timestamp", "timestamp")
        .with_title("Current Timestamp")
        .with_description("Current UTC timestamp")
        .with_mime_type("text/plain")
}

/// Get the timestamp content with current time.
#[must_use]
pub fn get_timestamp_content() -> ResourceContents {
    let now = Utc::now();
    ResourceContents::TextResourceContents {
        uri: "test://dynamic/timestamp".to_string(),
        mime_type: Some("text/plain".to_string()),
        text: format!("Current time: {}", now.to_rfc3339()),
        meta: None,
    }
}

/// Get the random dynamic resource.
#[must_use]
pub fn get_random_resource() -> Resource {
    Resource::new("test://dynamic/random", "random")
        .with_title("Random Data")
        .with_description("Random data for subscription testing")
        .with_mime_type("text/plain")
}

/// Get random content.
#[must_use]
pub fn get_random_content() -> ResourceContents {
    use rand::RngExt;
    let mut rng = rand::rng();
    let random_number: u64 = rng.random();
    let random_float: f64 = rng.random();

    ResourceContents::TextResourceContents {
        uri: "test://dynamic/random".to_string(),
        mime_type: Some("text/plain".to_string()),
        text: format!("Random number: {random_number}\nRandom float: {random_float:.10}"),
        meta: None,
    }
}

/// Get all dynamic resources.
#[must_use]
pub fn list_dynamic_resources() -> Vec<Resource> {
    vec![
        get_counter_resource(),
        get_timestamp_resource(),
        get_random_resource(),
    ]
}
