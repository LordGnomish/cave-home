// SPDX-License-Identifier: Apache-2.0
//! A connection whose other end has to take what it is sent.
//!
//! hyper has a time for the head of a request and none for an answer: it would
//! wait for ever for somebody who does not read. [`Patient`] stands between the
//! two. It also sees to it that the last answer arrives when the hub is done
//! with a connection and the browser is not.

use crate::limits::{TIME_FOR_AN_ANSWER, TIME_TO_HEAR};
use crate::portal::Ending;
use std::io::{self, IoSlice};
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep, sleep_until};

/// How much of what nobody wants any more is read before others have their
/// turn, in pieces of a KiB.
const PIECES_AT_ONCE: usize = 16;

/// A connection that fails with [`io::ErrorKind::TimedOut`] when what is
/// written to it is not gone within [`TIME_FOR_AN_ANSWER`], from the first
/// byte that is written to the next flush. hyper flushes after every answer
/// and every event.
pub struct Patient<T> {
    stream: T,
    /// The Portal waits for nobody who has had an answer when it stops.
    stopping: Ending,
    /// By when what is being written has to be gone, `None` if there is
    /// nothing.
    due: Option<Instant>,
    /// By when the browser has to be done, once everything has been written
    /// that ever will be. hyper flushes each time before it asks for the end,
    /// so this is not kept in `due`.
    listens_until: Option<Instant>,
    clock: Option<Pin<Box<Sleep>>>,
}

impl<T> Patient<T> {
    pub const fn new(stream: T, stopping: Ending) -> Self {
        Self {
            stream,
            stopping,
            due: None,
            listens_until: None,
            clock: None,
        }
    }

    /// Wait until it is `due`.
    fn wait(&mut self, due: Instant, context: &mut Context<'_>) -> Poll<()> {
        let clock = self.clock.get_or_insert_with(|| Box::pin(sleep_until(due)));
        if clock.deadline() != due {
            clock.as_mut().reset(due);
        }
        clock.as_mut().poll(context)
    }

    /// `written`, or the end of the patience if nothing could be written.
    fn in_time(
        &mut self,
        written: Poll<io::Result<usize>>,
        context: &mut Context<'_>,
    ) -> Poll<io::Result<usize>> {
        let due = *self
            .due
            .get_or_insert_with(|| Instant::now() + TIME_FOR_AN_ANSWER);
        if written.is_pending() {
            ready!(self.wait(due, context));
            return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
        }
        written
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Patient<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(context, buffer)
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin> AsyncWrite for Patient<T> {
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

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let flushed = Pin::new(&mut self.stream).poll_flush(context);
        if flushed.is_pending() {
            // An encrypted connection has taken it, and keeps it until there is room.
            return self
                .in_time(Poll::Pending, context)
                .map(|late| late.map(|_| ()));
        }
        self.due = None;
        flushed
    }

    /// End the connection in stages (RFC 9112, section 9.6). Once it is closed
    /// a browser that is still sending cannot do so any more, and may not see
    /// the answer. So this side says that it is done, and whatever comes is
    /// read and thrown away until the browser is done as well, for
    /// [`TIME_TO_HEAR`] at most.
    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let until = if let Some(until) = self.listens_until {
            until
        } else {
            ready!(Pin::new(&mut self.stream).poll_shutdown(context))?;
            *self.listens_until.insert(Instant::now() + TIME_TO_HEAR)
        };
        // Somebody who always has more to send never lets it come to a wait, so
        // the clock is looked at after every piece, and other connections have
        // their turn after some.
        for _ in 0..PIECES_AT_ONCE {
            let mut scratch = [0; 1024];
            let mut buffer = ReadBuf::new(&mut scratch);
            match Pin::new(&mut self.stream).poll_read(context, &mut buffer) {
                Poll::Ready(Ok(())) if !buffer.filled().is_empty() => {
                    if Instant::now() >= until {
                        return Poll::Ready(Ok(()));
                    }
                }
                // The other side is done as well, or gone.
                Poll::Ready(_) => return Poll::Ready(Ok(())),
                Poll::Pending if self.stopping.has_begun() => return Poll::Ready(Ok(())),
                Poll::Pending => return self.wait(until, context).map(Ok),
            }
        }
        context.waker().wake_by_ref();
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    //! The clock is paused: it stands still while something can be done and
    //! then moves to the end of the next wait.

    use super::Patient;
    use crate::limits::{TIME_FOR_AN_ANSWER, TIME_TO_HEAR};
    use crate::portal::Ending;
    use crate::testing::TestResult;
    use std::io::{self, ErrorKind};
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use std::time::Duration;
    use tokio::io::{
        AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf, duplex,
    };
    use tokio::sync::watch;
    use tokio::task::yield_now;
    use tokio::time::{Instant, sleep, sleep_until, timeout};

    /// What fits into the connection while nobody reads.
    const ROOM: usize = 100;
    const MOMENT: Duration = Duration::from_millis(1);

    /// The Portal stops when this is sent `true`, or dropped.
    type Stop = watch::Sender<bool>;

    fn connection() -> (Patient<DuplexStream>, DuplexStream, Stop) {
        let (hub, browser) = duplex(ROOM);
        let (stop, stopping) = Ending::new();
        (Patient::new(hub, stopping), browser, stop)
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_nobody_takes_ends_the_connection() -> TestResult {
        let (mut hub, _browser, _stop) = connection();
        let begun = Instant::now();
        let written = hub.write_all(&[1; ROOM + 1]).await;
        let error = written.err().ok_or("somebody has read it")?;
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert_eq!(begun.elapsed(), TIME_FOR_AN_ANSWER);
        Ok(())
    }

    /// A stream that takes everything at once and lets go of it only when somebody
    /// reads, as an encrypted one does.
    struct Hoarding(DuplexStream, Vec<u8>);

    impl AsyncRead for Hoarding {
        fn poll_read(
            mut self: Pin<&mut Self>,
            context: &mut Context<'_>,
            buffer: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_read(context, buffer)
        }
    }

    impl AsyncWrite for Hoarding {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.1.extend_from_slice(bytes);
            Poll::Ready(Ok(bytes.len()))
        }

        fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
            let Self(stream, waiting) = &mut *self;
            while !waiting.is_empty() {
                let count = std::task::ready!(Pin::new(&mut *stream).poll_write(context, waiting))?;
                waiting.drain(..count);
            }
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            mut self: Pin<&mut Self>,
            context: &mut Context<'_>,
        ) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_shutdown(context)
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_waits_in_the_connection_itself_has_no_more_time() -> TestResult {
        let (hub, _browser) = duplex(ROOM);
        let (_stop, stopping) = Ending::new();
        let mut hub = Patient::new(Hoarding(hub, Vec::new()), stopping);
        let begun = Instant::now();
        hub.write_all(&[1; ROOM + 1]).await?;
        assert_eq!(begun.elapsed(), Duration::ZERO);
        let flushed = timeout(2 * TIME_FOR_AN_ANSWER, hub.flush()).await?;
        let error = flushed.err().ok_or("somebody has read it")?;
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert_eq!(begun.elapsed(), TIME_FOR_AN_ANSWER);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_is_taken_in_the_last_moment_is_in_time() -> TestResult {
        let (mut hub, mut browser, _stop) = connection();
        let writes = async {
            hub.write_all(&[1; ROOM + 1]).await?;
            hub.flush().await
        };
        let reads = async {
            sleep(TIME_FOR_AN_ANSWER.saturating_sub(MOMENT)).await;
            browser.read_exact(&mut [0; ROOM + 1]).await
        };
        let (written, read) = tokio::join!(writes, reads);
        written?;
        read?;
        Ok(())
    }

    /// Somebody who takes a byte now and then does not have the connection for
    /// ever.
    #[tokio::test(start_paused = true)]
    async fn the_time_is_for_the_whole_answer() -> TestResult {
        let (mut hub, mut browser, _stop) = connection();
        let begun = Instant::now();
        let writes = async {
            let written = hub.write_all(&[1; 10 * ROOM]).await;
            (written, begun.elapsed())
        };
        let reads = async {
            while browser.read_u8().await.is_ok() {
                sleep(Duration::from_secs(1)).await;
                if begun.elapsed() > 2 * TIME_FOR_AN_ANSWER {
                    break;
                }
            }
        };
        let ((written, took), ()) = tokio::join!(writes, reads);
        let error = written.err().ok_or("it went on and on")?;
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert_eq!(took, TIME_FOR_AN_ANSWER);
        Ok(())
    }

    /// The events of a page that is open all day have their time one by one.
    #[tokio::test(start_paused = true)]
    async fn every_answer_has_a_time_of_its_own() -> TestResult {
        let (mut hub, mut browser, _stop) = connection();
        for _ in 0..10 {
            let writes = async {
                hub.write_all(&[1; ROOM + 1]).await?;
                hub.flush().await
            };
            let reads = async {
                sleep(TIME_FOR_AN_ANSWER / 2).await;
                browser.read_exact(&mut [0; ROOM + 1]).await
            };
            let (written, read) = tokio::join!(writes, reads);
            written?;
            read?;
        }
        Ok(())
    }

    /// The browser is told at once that this was all, and has a while to be
    /// done as well.
    #[tokio::test(start_paused = true)]
    async fn a_connection_is_closed_when_both_sides_are_done() -> TestResult {
        let second = Duration::from_secs(1);
        for (is_done_after, waits) in [
            (Duration::ZERO, Duration::ZERO),
            (second, second),
            (TIME_TO_HEAR + second, TIME_TO_HEAR),
        ] {
            let (mut hub, mut browser, _stop) = connection();
            hub.write_all(b"the end").await?;
            let begun = Instant::now();
            let ends = async {
                let done = hub.shutdown().await;
                (done, begun.elapsed())
            };
            let reads = async {
                let mut heard = String::new();
                let read = browser.read_to_string(&mut heard).await;
                let took = begun.elapsed();
                sleep(is_done_after).await;
                drop(browser);
                read.map(|_| (heard, took))
            };
            let ((done, took), heard) = tokio::join!(ends, reads);
            done?;
            assert_eq!(heard?, ("the end".to_owned(), Duration::ZERO));
            assert_eq!(took, waits);
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_is_done_is_closed_at_once_when_the_portal_stops() -> TestResult {
        let (mut hub, mut browser, stop) = connection();
        browser.write_all(b"a story").await?;
        stop.send(true)?;
        let begun = Instant::now();
        hub.shutdown().await?;
        assert_eq!(begun.elapsed(), Duration::ZERO);
        Ok(())
    }

    /// A browser that is still sending hears the answer: nothing is closed
    /// before it has stopped.
    #[tokio::test(start_paused = true)]
    async fn a_browser_that_is_still_sending_is_listened_to_for_a_while() -> TestResult {
        for (sends_for, waits) in [
            (Duration::from_secs(1), Duration::from_secs(1)),
            (Duration::from_secs(60), TIME_TO_HEAR),
        ] {
            let (mut hub, mut browser, _stop) = connection();
            browser.write_all(b"a long story").await?;
            hub.write_all(b"too long").await?;
            let begun = Instant::now();
            let ends = async {
                let done = hub.shutdown().await;
                // The connection is closed when it is done with it.
                drop(hub);
                (done, begun.elapsed())
            };
            let sends = async {
                while begun.elapsed() < sends_for {
                    let next = begun.elapsed() + Duration::from_millis(100);
                    if browser.write_all(b" and then").await.is_err() {
                        break;
                    }
                    sleep_until(begun + next).await;
                }
                let mut heard = String::new();
                let read = browser.read_to_string(&mut heard).await;
                drop(browser);
                read.map(|_| heard)
            };
            let ((done, took), heard) = tokio::join!(ends, sends);
            done?;
            assert_eq!(took, waits);
            assert_eq!(heard?, "too long");
        }
        Ok(())
    }

    /// Somebody who always has something more to send.
    struct Endless;

    impl AsyncRead for Endless {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buffer: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            buffer.put_slice(b"and then");
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncWrite for Endless {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(bytes.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// There is never a moment in which nothing can be done, so the clock is
    /// the real one. Other connections have their turn all the same.
    #[tokio::test]
    async fn a_browser_that_never_stops_sending_is_not_listened_to_for_ever() -> TestResult {
        let begun = Instant::now();
        let (_stop, stopping) = Ending::new();
        let mut hub = Patient::new(Endless, stopping);
        let another = async {
            yield_now().await;
            begun.elapsed()
        };
        let (done, waited) = tokio::join!(timeout(4 * TIME_TO_HEAR, hub.shutdown()), another);
        done??;
        assert!(begun.elapsed() >= TIME_TO_HEAR);
        assert!(waited < TIME_TO_HEAR / 2, "{waited:?}");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_browser_that_has_gone_quiet_is_not_listened_to_for_ever() -> TestResult {
        let (mut hub, mut browser, _stop) = connection();
        browser.write_all(b"a long story").await?;
        let begun = Instant::now();
        timeout(4 * TIME_TO_HEAR, hub.shutdown()).await??;
        assert_eq!(begun.elapsed(), TIME_TO_HEAR);
        Ok(())
    }
}
