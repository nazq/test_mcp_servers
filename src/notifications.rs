//! Server-wide change events, fanned out to every open subscription.
//!
//! Tools publish a [`ServerEvent`] on the [`NotificationHub`]; each open
//! subscription holds a receiver and forwards the events its client asked
//! for. Two kinds of subscription read from the hub:
//!
//! - `subscriptions/listen` streams (protocol `2026-07-28`), driven by
//!   [`ServerHandler::listen`](rmcp::ServerHandler::listen), and
//! - legacy sessions, which opted in with `resources/subscribe` and receive
//!   plain notifications on the session's stream.

use std::time::Duration;

use tokio::sync::broadcast;

/// Resources whose content changes on its own, so subscribers are told about
/// an update on every [`TICK_INTERVAL`] without anyone publishing an event.
pub const TICKING_RESOURCES: &[&str] = &["test://dynamic/timestamp", "test://dynamic/random"];

/// How often subscribers of a [`TICKING_RESOURCES`] entry are notified.
pub const TICK_INTERVAL: Duration = Duration::from_secs(1);

/// Events kept for a subscriber that falls behind before it starts missing them.
const EVENT_BUFFER: usize = 64;

/// A change clients may have subscribed to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerEvent {
    /// The tool list changed.
    ToolsChanged,
    /// The prompt list changed.
    PromptsChanged,
    /// The resource list changed.
    ResourcesChanged,
    /// The content of the resource at this URI changed.
    ResourceUpdated(String),
    /// Every `subscriptions/listen` stream should end gracefully.
    CloseSubscriptions,
}

/// Broadcasts [`ServerEvent`]s to every open subscription.
#[derive(Debug, Clone)]
pub struct NotificationHub {
    sender: broadcast::Sender<ServerEvent>,
}

impl NotificationHub {
    /// Create a hub with no subscribers.
    #[must_use]
    pub fn new() -> Self {
        let (sender, _) = broadcast::channel(EVENT_BUFFER);
        Self { sender }
    }

    /// Publish an event and return how many subscriptions it was handed to.
    #[expect(
        clippy::must_use_candidate,
        reason = "the subscriber count is informational; most callers only publish"
    )]
    pub fn publish(&self, event: ServerEvent) -> usize {
        // An error only means nobody is subscribed right now.
        self.sender.send(event).unwrap_or(0)
    }

    /// Start receiving events published from now on.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        self.sender.subscribe()
    }

    /// Number of open subscriptions.
    #[must_use]
    pub fn subscriber_count(&self) -> usize {
        self.sender.receiver_count()
    }
}

impl Default for NotificationHub {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_without_subscribers_reaches_nobody() {
        let hub = NotificationHub::default();
        assert_eq!(hub.subscriber_count(), 0);
        assert_eq!(hub.publish(ServerEvent::ToolsChanged), 0);
    }

    #[tokio::test]
    async fn every_subscriber_receives_each_event() {
        let hub = NotificationHub::new();
        let mut first = hub.subscribe();
        let mut second = hub.subscribe();
        assert_eq!(hub.subscriber_count(), 2);

        let event = ServerEvent::ResourceUpdated("test://dynamic/counter".to_string());
        assert_eq!(hub.publish(event.clone()), 2);
        assert_eq!(first.recv().await.unwrap(), event);
        assert_eq!(second.recv().await.unwrap(), event);
    }

    #[tokio::test]
    async fn subscribers_only_see_events_published_after_they_joined() {
        let hub = NotificationHub::new();
        hub.publish(ServerEvent::PromptsChanged);
        let mut late = hub.subscribe();
        hub.publish(ServerEvent::ResourcesChanged);
        assert_eq!(late.recv().await.unwrap(), ServerEvent::ResourcesChanged);
    }
}
