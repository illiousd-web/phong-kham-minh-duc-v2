//! Per-listener commit admission. Never retain the mutex across I/O, request
//! processing, constraint checks, integrity checks or a PostgreSQL reply.
use super::{Error, Result};
use std::{
    future::{Future, poll_fn},
    pin::pin,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio_postgres::Transaction;

// A live request retains its generation by identity; closing and reopening
// cannot make an old ticket valid again, even across repeated recoveries.
type Epoch = Option<Arc<()>>;

#[derive(Clone)]
pub struct CommitGate(Arc<Mutex<Epoch>>);

impl Default for CommitGate {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Some(Arc::new(())))))
    }
}

#[derive(Clone)]
pub struct CommitTicket {
    gate: CommitGate,
    epoch: Arc<()>,
}

impl CommitGate {
    pub fn admit(&self) -> Option<CommitTicket> {
        Some(CommitTicket {
            gate: self.clone(),
            epoch: self.0.lock().ok()?.clone()?,
        })
    }

    /// True only on transition. A successful probe while healthy must not
    /// invalidate admitted requests. A poisoned gate can never admit again.
    pub fn publish(&self, healthy: bool) -> bool {
        let Ok(mut current) = self.0.lock() else {
            return false;
        };
        if current.is_some() == healthy {
            return false;
        }
        *current = healthy.then(|| Arc::new(()));
        true
    }
}

impl CommitTicket {
    fn fence(&self) -> Result<MutexGuard<'_, Epoch>> {
        let state = self.gate.0.lock().map_err(|_| Error::IntegrityFailed)?;
        if !state.as_ref().is_some_and(|e| Arc::ptr_eq(e, &self.epoch)) {
            return Err(Error::IntegrityFailed);
        }
        Ok(state)
    }

    pub fn check(&self) -> Result<()> {
        self.fence().map(drop)
    }

    /// Linearize submission against publish(), not just a check before await.
    /// tokio-postgres 0.7.19 enqueues COMMIT on the first poll of
    /// Transaction::commit (Client::batch_execute -> InnerClient::send).
    /// Once queued, await the real result without holding the fence: a later
    /// closure cannot revoke an already-submitted COMMIT or change its reply.
    async fn submit(&self, commit: impl Future<Output = Result<()>>) -> Result<()> {
        let mut commit = pin!(commit);
        let mut submitted = false;
        poll_fn(|cx| {
            if submitted {
                return commit.as_mut().poll(cx);
            }
            let _guard = self.fence()?;
            submitted = true;
            commit.as_mut().poll(cx)
        })
        .await
    }
}

pub(super) async fn commit(
    tx: Transaction<'_>,
    ticket: Option<&CommitTicket>,
    controlled: bool,
) -> Result<()> {
    if let Some(ticket) = ticket {
        ticket.check()?;
        // Deferred FKs and constraint triggers can themselves wait on locks.
        // Drain those before final verification and the commit fence.
        tx.batch_execute("SET CONSTRAINTS ALL IMMEDIATE").await?;
    }
    if controlled {
        crate::integrity::verify_integrity(&tx)
            .await
            .map_err(|_| Error::Unavailable)?;
    }
    // Failure before the first poll drops the uncommitted Transaction and
    // rolls back business data, session changes, audit and request receipts.
    let commit = async move { tx.commit().await.map_err(Error::from) };
    match ticket {
        Some(ticket) => ticket.submit(commit).await,
        None => commit.await, // Local store/maintenance callers, no HTTP listener.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::Poll;

    #[tokio::test]
    async fn close_revokes_old_commit_even_after_recovery_but_not_dispatched_commit() {
        let gate = CommitGate::default();
        let old = gate.admit().unwrap();
        assert!(!gate.publish(true));
        let mut polled = false;
        let submitted = old.submit(poll_fn(|cx| {
            if polled {
                return Poll::Ready(Ok(()));
            }
            // Exactly the submission poll is under the same fence as close.
            assert!(gate.0.try_lock().is_err());
            polled = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }));
        let mut submitted = pin!(submitted);
        poll_fn(|cx| {
            assert!(submitted.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        assert!(gate.publish(false));
        assert!(gate.admit().is_none());
        assert_eq!(
            old.submit(async { panic!("closed") }).await,
            Err(Error::IntegrityFailed)
        );
        assert!(gate.publish(true));
        assert_eq!(
            old.submit(async { panic!("stale") }).await,
            Err(Error::IntegrityFailed)
        );
        gate.admit()
            .unwrap()
            .submit(async { Ok(()) })
            .await
            .unwrap();
        submitted.await.unwrap();
    }
}
