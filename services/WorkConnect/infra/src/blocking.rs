//! Admission for blocking cryptographic work, independent of request lifetime.

use std::sync::Arc;
use tokio::sync::Semaphore;
use work_connect_domain::Failure;

/// One connection's shared limit for SAML verification and token signing.
#[derive(Clone)]
pub struct CpuBudget {
    slots: Arc<Semaphore>,
}

impl Default for CpuBudget {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(16)),
        }
    }
}

impl CpuBudget {
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
    ) -> Result<T, Failure> {
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| Failure::Unavailable)?;
        tokio::task::spawn_blocking(move || {
            // Dropping the waiting future does not stop a blocking job.
            let _permit = permit;
            work()
        })
        .await
        .map_err(|_| Failure::Unavailable)?
    }
}

#[cfg(test)]
mod tests {
    use super::{CpuBudget, Failure};
    use std::{future::ready, time::Duration};
    use tokio::{sync::oneshot, time::timeout};

    #[tokio::test]
    async fn cancelled_callers_leave_work_charged_until_exit(
    ) -> Result<(), Box<dyn std::error::Error>> {
        // Only a deadlock guard. Channels, not elapsed time, order the assertions.
        timeout(Duration::from_secs(30), exercise_cancellation()).await?
    }

    async fn exercise_cancellation() -> Result<(), Box<dyn std::error::Error>> {
        let connection = CpuBudget::default();
        let peer_adapter = connection.clone();
        let mut releases = Vec::new();
        for _ in 0..16 {
            let (entered, started) = oneshot::channel();
            let (release, wait) = oneshot::channel::<()>();
            releases.push(release);
            // Drop the caller only after the worker has entered the barrier.
            tokio::select! {
                result = connection.run(move || {
                    entered.send(()).map_err(|()| Failure::Unavailable)?;
                    wait.blocking_recv().map_err(|_| Failure::Unavailable)
                }) => panic!("worker finished before release: {result:?}"),
                signal = started => signal?,
            }
        }

        let (submitted, mut observed) = oneshot::channel();
        tokio::select! {
            biased;
            result = peer_adapter.run(move || {
                submitted.send(()).map_err(|()| Failure::Unavailable)
            }) => assert_eq!(result, Err(Failure::Unavailable)),
            () = ready(()) => panic!("overload must not queue"),
        }
        assert_eq!(
            observed.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
        assert_eq!(CpuBudget::default().run(|| Ok(42)).await, Ok(42));

        // Dropping the senders also unblocks workers on any early test exit.
        for release in releases {
            release.send(()).map_err(|()| "worker already exited")?;
        }
        drop(connection.slots.acquire_many(16).await?);
        assert_eq!(peer_adapter.run(|| Ok(7)).await, Ok(7));
        Ok(())
    }
}
