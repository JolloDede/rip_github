//! The queue between an SSH channel and git's stdin, with a limit on how much
//! of a push it holds in memory.
//!
//! The session loop hands over what the client sent with [`StdinSender::send`].
//! While more than [`SOFT_LIMIT`] is queued, `send` waits, so the loop stops
//! reading from the connection and the client has to slow down to git's pace.
//!
//! That loop also sends git's output. If git is stuck writing output, waiting
//! for it to read would never end, so `send` returns early while output is
//! waiting ([`Flow::output_waiting`]). A client that never reads that output
//! could still fill the queue, so above [`HARD_LIMIT`] the connection is dropped.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};

use tokio::{
    sync::{Notify, mpsc},
    time::timeout,
};

/// Bytes queued before the client is made to wait.
const SOFT_LIMIT: usize = 4 * 1024 * 1024;
/// Bytes queued before the connection is dropped.
const HARD_LIMIT: usize = 64 * 1024 * 1024;
/// How long git may go without reading anything before the connection is dropped.
const STALL_TIMEOUT: Duration = Duration::from_secs(600);

/// What the two ends of the queue know about each other.
#[derive(Default)]
pub struct Flow {
    queued: AtomicUsize,
    outputs_waiting: AtomicUsize,
    /// The receiver is gone: git stopped reading.
    closed: AtomicBool,
    /// Something above changed. Only the one `send` of a channel waits on it.
    changed: Notify,
}

impl Flow {
    /// Marks output as waiting for the session loop until the guard is dropped.
    pub fn output_waiting(&self) -> OutputWaiting<'_> {
        self.outputs_waiting.fetch_add(1, SeqCst);
        self.changed.notify_one();
        OutputWaiting(self)
    }
}

pub struct OutputWaiting<'a>(&'a Flow);

impl Drop for OutputWaiting<'_> {
    fn drop(&mut self) {
        self.0.outputs_waiting.fetch_sub(1, SeqCst);
    }
}

pub struct StdinSender {
    chunks: mpsc::UnboundedSender<Vec<u8>>,
    flow: Arc<Flow>,
}

pub struct StdinReceiver {
    chunks: mpsc::UnboundedReceiver<Vec<u8>>,
    flow: Arc<Flow>,
}

pub fn channel() -> (StdinSender, StdinReceiver, Arc<Flow>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let flow = Arc::new(Flow::default());
    (
        StdinSender { chunks: tx, flow: flow.clone() },
        StdinReceiver { chunks: rx, flow: flow.clone() },
        flow,
    )
}

impl StdinSender {
    /// Queues `chunk`, then waits until there is room for more (see the module
    /// docs). An error means the connection should be dropped. A chunk for a
    /// git that stopped reading is thrown away; its output says why.
    pub async fn send(&self, chunk: Vec<u8>) -> io::Result<()> {
        let flow = &self.flow;
        flow.queued.fetch_add(chunk.len(), SeqCst);
        if self.chunks.send(chunk).is_err() {
            return Ok(());
        }
        loop {
            let queued = flow.queued.load(SeqCst);
            if queued <= SOFT_LIMIT || flow.closed.load(SeqCst) {
                return Ok(());
            }
            if flow.outputs_waiting.load(SeqCst) > 0 {
                if queued > HARD_LIMIT {
                    return Err(io::Error::other("the client sends without reading git's output"));
                }
                return Ok(());
            }
            if timeout(STALL_TIMEOUT, flow.changed.notified()).await.is_err() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "git stopped reading its input"));
            }
        }
    }
}

impl StdinReceiver {
    /// The next chunk; `None` once the sender is gone and the queue is empty.
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        self.chunks.recv().await
    }

    /// Says that `len` bytes were passed on to git.
    pub fn written(&self, len: usize) {
        self.flow.queued.fetch_sub(len, SeqCst);
        self.flow.changed.notify_one();
    }
}

impl Drop for StdinReceiver {
    fn drop(&mut self) {
        self.flow.closed.store(true, SeqCst);
        self.flow.changed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: usize = 1024 * 1024;

    /// Whether `send` is still waiting after a moment.
    async fn waits(tx: &StdinSender, len: usize) -> bool {
        timeout(Duration::from_millis(50), tx.send(vec![0; len])).await.is_err()
    }

    #[tokio::test]
    async fn a_full_queue_makes_the_sender_wait() {
        let (tx, mut rx, _flow) = channel();
        assert!(!waits(&tx, SOFT_LIMIT).await);
        assert!(waits(&tx, MB).await);

        // Once git has read enough, there is room again.
        let task = tokio::spawn(async move { tx.send(vec![0; MB]).await });
        for _ in 0..2 {
            let chunk = rx.recv().await.unwrap();
            rx.written(chunk.len());
        }
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn waiting_output_lets_the_sender_go_up_to_the_hard_limit() {
        let (tx, _rx, flow) = channel();
        assert!(waits(&tx, SOFT_LIMIT + MB).await);
        let _waiting = flow.output_waiting();
        assert!(!waits(&tx, MB).await);
        assert!(tx.send(vec![0; HARD_LIMIT]).await.is_err());
    }

    #[tokio::test]
    async fn a_git_that_stopped_reading_does_not_block() {
        let (tx, rx, _flow) = channel();
        assert!(waits(&tx, SOFT_LIMIT + MB).await);
        drop(rx);
        assert!(!waits(&tx, SOFT_LIMIT + MB).await);
    }
}
