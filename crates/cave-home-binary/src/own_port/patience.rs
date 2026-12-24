// SPDX-License-Identifier: Apache-2.0
//! A connection whose other end has to take what it is sent, and to be done at
//! some time.
//!
//! hyper has a time for the head of a request and none for an answer: it would
//! wait for ever for somebody who does not read. [`Patient`] stands between the
//! two. It also hears when the reader of a watch is gone, and sees to it that
//! an answer arrives when the home is done with a connection and the other side
//! is not. The page of the home has the same (cave-home-portal-server,
//! `src/patience.rs`).

use super::crowd::Caller;
use super::limits::{TIME_FOR_AN_ANSWER, TIME_TO_HEAR};
use std::io::{self, ErrorKind, IoSlice};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll, ready};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::watch as flag;
use tokio::time::{Instant, Sleep, sleep_until};

/// How much of what nobody asks for any more is read before others have their
/// turn, in pieces of 4 KiB.
const PIECES_AT_ONCE: usize = 16;

/// A connection that fails with [`ErrorKind::TimedOut`] when what is written to
/// it is not gone within [`TIME_FOR_AN_ANSWER`], from the first byte that is
/// written to the end of the next flush. hyper flushes after every answer and
/// every event.
pub struct Patient<'a, T> {
    stream: T,
    /// Who is at the other end. If the answer is a watch, nothing that comes
    /// from there counts any more but that they are gone, and the connection
    /// fails with [`ErrorKind::BrokenPipe`].
    caller: &'a Caller,
    /// Nobody who has had an answer is waited for when the port closes.
    closing: flag::Receiver<bool>,
    /// By when what is being written has to be gone, `None` if there is
    /// nothing.
    due: Option<Instant>,
    /// By when the other side has to be done, once everything has been written
    /// that ever will be.
    hears_until: Option<Instant>,
    clock: Option<Pin<Box<Sleep>>>,
}

impl<'a, T> Patient<'a, T> {
    pub const fn new(stream: T, caller: &'a Caller, closing: flag::Receiver<bool>) -> Self {
        Self {
            stream,
            caller,
            closing,
            due: None,
            hears_until: None,
            clock: None,
        }
    }

    /// Wait until it is `due`.
    fn wait(&mut self, due: Instant, context: &mut Context<'_>) -> Poll<()> {
        // Somebody who always has more to send never lets it come to a wait.
        if Instant::now() >= due {
            return Poll::Ready(());
        }
        let clock = self.clock.get_or_insert_with(|| Box::pin(sleep_until(due)));
        if clock.deadline() != due {
            clock.as_mut().reset(due);
        }
        clock.as_mut().poll(context)
    }

    /// `done`, or the end of the patience if the other side does not take
    /// anything.
    fn in_time<R>(
        &mut self,
        done: Poll<io::Result<R>>,
        context: &mut Context<'_>,
    ) -> Poll<io::Result<R>> {
        let due = *self
            .due
            .get_or_insert_with(|| Instant::now() + TIME_FOR_AN_ANSWER);
        if done.is_pending() {
            ready!(self.wait(due, context));
            return Poll::Ready(Err(ErrorKind::TimedOut.into()));
        }
        done
    }
}

impl<T: AsyncRead + Unpin> Patient<'_, T> {
    /// Read whatever comes and throw it away, until the other side is done with
    /// sending, or gone.
    fn poll_done(&mut self, context: &mut Context<'_>) -> Poll<()> {
        for _ in 0..PIECES_AT_ONCE {
            let mut scratch = [0; 4096];
            let mut buffer = ReadBuf::new(&mut scratch);
            let read = Pin::new(&mut self.stream).poll_read(context, &mut buffer);
            if ready!(read).is_err() || buffer.filled().is_empty() {
                return Poll::Ready(());
            }
        }
        context.waker().wake_by_ref();
        Poll::Pending
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Patient<'_, T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(context, buffer)
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin> AsyncWrite for Patient<'_, T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write(context, bytes);
        self.in_time(written, context)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        parts: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write_vectored(context, parts);
        self.in_time(written, context)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    /// An encrypted connection has something left to send here.
    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let flushed = Pin::new(&mut self.stream).poll_flush(context);
        ready!(self.in_time(flushed, context))?;
        self.due = None;
        // hyper flushes whenever something happens on the connection, and does
        // not read any more once it has begun with the answer.
        if self.caller.is_watched.load(Ordering::Relaxed) && self.poll_done(context).is_ready() {
            return Poll::Ready(Err(ErrorKind::BrokenPipe.into()));
        }
        Poll::Ready(Ok(()))
    }

    /// End the connection in stages (RFC 9112, section 9.6). Once it is closed
    /// somebody who is still sending cannot do so any more, and may not see the
    /// answer. So this side says that it is done, and whatever comes is thrown
    /// away until the other side is done as well, for [`TIME_TO_HEAR`] at most.
    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let until = if let Some(until) = self.hears_until {
            until
        } else {
            let shut = Pin::new(&mut self.stream).poll_shutdown(context);
            ready!(self.in_time(shut, context))?;
            self.caller.is_answered.store(true, Ordering::Relaxed);
            *self.hears_until.insert(Instant::now() + TIME_TO_HEAR)
        };
        let is_over = self.poll_done(context).is_ready() || super::has_flipped(&self.closing);
        if is_over || self.wait(until, context).is_ready() {
            return Poll::Ready(Ok(()));
        }
        Poll::Pending
    }
}
