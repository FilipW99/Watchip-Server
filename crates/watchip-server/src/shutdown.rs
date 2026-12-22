//! Stopping or restarting the server from inside it.

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::watch;

/// Why the server stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Ctrl-C, or the service manager stopping it.
    Stop,
    /// An update was installed: run this program in place of the old one.
    Restart(PathBuf),
}

/// Lets any part of the server ask for it to stop, and the server wait for
/// that. Only the first request counts.
#[derive(Clone)]
pub struct Shutdown(Arc<watch::Sender<Option<Outcome>>>);

impl Default for Shutdown {
    fn default() -> Self {
        Self(Arc::new(watch::Sender::new(None)))
    }
}

impl Shutdown {
    pub fn request(&self, outcome: Outcome) {
        self.0.send_if_modified(|current| {
            if current.is_none() {
                *current = Some(outcome);
                true
            } else {
                false
            }
        });
    }

    /// The request made so far, if any.
    pub fn requested(&self) -> Option<Outcome> {
        self.0.borrow().clone()
    }

    /// Waits until a stop or restart is requested.
    pub async fn wait(&self) -> Outcome {
        let mut receiver = self.0.subscribe();
        // The sender lives in `self`, so this can't fail.
        let outcome = receiver
            .wait_for(Option::is_some)
            .await
            .map(|value| value.clone())
            .ok()
            .flatten();
        outcome.unwrap_or(Outcome::Stop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn first_request_wins() {
        let shutdown = Shutdown::default();
        assert_eq!(shutdown.requested(), None);
        let waiter = tokio::spawn({
            let shutdown = shutdown.clone();
            async move { shutdown.wait().await }
        });
        shutdown.request(Outcome::Restart("/opt/watchip/watchip".into()));
        shutdown.request(Outcome::Stop);
        assert_eq!(
            waiter.await.unwrap(),
            Outcome::Restart("/opt/watchip/watchip".into())
        );
        assert_eq!(shutdown.wait().await, shutdown.requested().unwrap());
    }
}
