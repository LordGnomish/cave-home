// SPDX-License-Identifier: Apache-2.0
//! Where messages come in and go out: the board, its file, and everybody who
//! is listening at the moment.

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const ROOM: Room = Room {
        messages: 1000,
        bytes: 1_000_000,
        waiting: 1,
    };

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> io::Result<Self> {
            let folder = std::env::temp_dir().join(format!(
                "cave-home-notify-post-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder)?;
            Ok(Self(folder))
        }

        fn open(&self) -> io::Result<Post> {
            Post::open(&self.0, ["a", "b"], ROOM)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn message(topic: &str, id: &str, after: u64) -> Message {
        let time = now() + after;
        let mut message = Message::new(id.to_owned(), Event::Message, topic, time);
        message.expires = Some(time + 100);
        message
    }

    fn full(_: Full) -> &'static str {
        "there is no room"
    }

    fn topics() -> Vec<String> {
        vec!["a".to_owned()]
    }

    /// A listener that does not listen for a while misses nothing, and hears
    /// nothing twice.
    #[tokio::test]
    async fn who_is_slow_misses_nothing() -> TestResult {
        let scratch = Scratch::new("slow")?;
        let post = scratch.open()?;
        let (before, mut listener) = post.listen(&topics(), &Since::All, false);
        assert!(before.is_empty());
        for number in 0..600 {
            let topic = if number % 2 == 0 { "a" } else { "b" };
            post.publish(message(topic, &number.to_string(), 0), Vec::new())
                .await
                .map_err(full)?;
        }
        for number in 0..300 {
            let heard = listener.next().await.ok_or("no more")?;
            assert_eq!(heard.id, (2 * number).to_string());
        }
        post.publish(message("a", "last", 0), Vec::new())
            .await
            .map_err(full)?;
        assert_eq!(listener.next().await.ok_or("no more")?.id, "last");
        Ok(())
    }

    #[tokio::test]
    async fn what_is_not_kept_is_heard_and_forgotten() -> TestResult {
        let scratch = Scratch::new("forgotten")?;
        let post = scratch.open()?;
        let (_, mut listener) = post.listen(&topics(), &Since::Nothing, false);
        let mut fleeting = message("a", "1", 0);
        fleeting.expires = None;
        post.publish(fleeting, Vec::new()).await.map_err(full)?;
        assert_eq!(listener.next().await.ok_or("no more")?.id, "1");
        assert!(post.listen(&topics(), &Since::All, false).0.is_empty());
        Ok(())
    }

    /// The hub was off when the time of a message came.
    #[tokio::test]
    async fn what_waited_over_a_restart_is_delivered() -> TestResult {
        let scratch = Scratch::new("restart")?;
        let post = scratch.open()?;
        post.publish(message("a", "1", 1), Vec::new())
            .await
            .map_err(full)?;
        let refused = post.publish(message("a", "2", 1), Vec::new()).await;
        assert_eq!(refused.err(), Some(Full));
        drop(post);
        let post = scratch.open()?;
        let (before, mut listener) = post.listen(&topics(), &Since::All, false);
        assert!(before.is_empty());
        tokio::select! {
            () = post.look_after_time() => return Err("the time stands still".into()),
            heard = listener.next() => assert_eq!(heard.ok_or("no more")?.id, "1"),
        }
        drop((listener, post));
        let post = scratch.open()?;
        assert_eq!(post.listen(&topics(), &Since::All, false).0.len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn half_a_line_is_no_harm() -> TestResult {
        let scratch = Scratch::new("half")?;
        let post = scratch.open()?;
        for id in ["1", "2"] {
            post.publish(message("a", id, 0), Vec::new())
                .await
                .map_err(full)?;
        }
        drop(post);
        let path = scratch.0.join(FILE_NAME);
        let content = std::fs::read(&path)?;
        std::fs::write(&path, &content[..content.len() - 10])?;
        let post = scratch.open()?;
        let (before, _) = post.listen(&topics(), &Since::All, false);
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].id, "1");
        Ok(())
    }
}
