// SPDX-License-Identifier: Apache-2.0

#[cfg(test)]
mod tests {
    use super::*;

    /// Another home may have the folder once this one has let go of it.
    #[test]
    fn nothing_is_put_there_after_the_end() -> Result<(), Box<dyn std::error::Error>> {
        let name = format!("cave-home-weather-shelf-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)?;
        let shelf = Shelf::below(&folder);
        let kept = |asked| Kept {
            address: "here".to_owned(),
            forecast: None,
            modified: None,
            asked,
            next: 0,
        };
        let asked = |address| shelf.take(address).map(|kept| kept.asked);
        shelf.put(&kept(1))?;
        assert_eq!((asked("here"), asked("there")), (Some(1), None));
        shelf.close();
        shelf.put(&kept(2))?;
        assert_eq!(asked("here"), Some(1));
        fs::remove_dir_all(&folder)?;
        Ok(())
    }
}
