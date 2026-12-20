//! Resume committed and abandoned project publications on every replica.
use manifesto_application::ProjectPublications;
use std::time::Duration;
use tokio::{sync::watch, task::JoinHandle, time::MissedTickBehavior};

pub struct Dispatcher {
    publications: ProjectPublications,
    shutdown: watch::Sender<bool>,
}

impl Dispatcher {
    pub(super) fn new(publications: ProjectPublications) -> Self {
        Self {
            publications,
            shutdown: watch::channel(false).0,
        }
    }

    pub(super) fn start(&self) -> JoinHandle<anyhow::Result<()>> {
        let publications = self.publications.clone();
        let mut shutdown = self.shutdown.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(5));
            tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
            while !*shutdown.borrow() {
                tokio::select! {
                    biased;
                    _ = shutdown.changed() => break,
                    _ = tick.tick() => {}
                }
                tokio::select! {
                    biased;
                    _ = shutdown.changed() => break,
                    result = publications.reconcile() => {
                        if result.is_err() {
                            tracing::warn!("Protected project receipts remain pending");
                        }
                    }
                }
            }
            Ok(())
        })
    }

    pub(super) fn stop(&self) {
        self.shutdown.send_replace(true);
    }
}
