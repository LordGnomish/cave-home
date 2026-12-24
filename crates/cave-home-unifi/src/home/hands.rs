// SPDX-License-Identifier: Apache-2.0
//! Work for the home: commands and pictures.
//!
//! It is done on the runtime of the adapter, whoever asks for it, because the
//! connections to the console belong to that runtime. When the adapter stops,
//! what is on its way ends as well.

use crate::error::{Result, UnifiError};
use std::future::Future;
use std::sync::Arc;
use tokio::runtime::Handle;
use tokio::sync::{RwLock, watch};
use tokio::task::JoinHandle;

/// Whoever can do something at the console.
#[derive(Clone)]
pub struct Hands {
    runtime: Handle,
    stop: watch::Receiver<bool>,
    /// Shared by everything that is being done.
    busy: Arc<RwLock<()>>,
}

/// Ends its task when it is dropped: nobody waits for that any more.
struct Work<T>(JoinHandle<T>);

impl<T> Drop for Work<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Hands {
    pub fn new(runtime: Handle, stop: watch::Receiver<bool>) -> Self {
        Self {
            runtime,
            stop,
            busy: Arc::default(),
        }
    }

    /// Do `work`, and wait until it is done.
    ///
    /// # Errors
    /// That of the work, or the adapter has stopped.
    pub async fn work<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        let ended = || UnifiError::Transport("your home does not listen to it".to_owned());
        let mut stop = self.stop.clone();
        let busy = self.busy.clone().read_owned().await;
        let mut task = Work(self.runtime.spawn(async move {
            let _busy = busy;
            tokio::select! {
                biased;
                () = has_ended(&mut stop) => Err(ended()),
                done = work => done,
            }
        }));
        (&mut task.0).await.unwrap_or_else(|_| Err(ended()))
    }

    /// Wait until nothing is being done any more. The adapter has stopped
    /// before, so nothing new begins.
    pub async fn rest(&self) {
        let _nobody = self.busy.write().await;
    }
}

/// Wait until the adapter stops, or is dropped.
pub async fn has_ended(stop: &mut watch::Receiver<bool>) {
    // An error says that nobody can tell any more.
    let _ = stop.wait_for(|stop| *stop).await;
}
