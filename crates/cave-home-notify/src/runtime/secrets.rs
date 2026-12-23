// SPDX-License-Identifier: Apache-2.0
//! Texts nobody can guess, from the random source of the operating system.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_has_its_form() -> io::Result<()> {
        assert_eq!(token()?.len(), 32);
        assert!(token()?.starts_with("tk_"));
        assert!(is_id(&id()?));
        assert!(!is_id("1700000000"));
        assert!(!is_id("abcdefghijk-"));
        let password = password()?;
        assert_eq!(password.split('-').count(), 6);
        assert!(password.split('-').all(|group| group.len() == 4));
        assert_ne!(answer()?, answer()?);
        Ok(())
    }

    #[test]
    fn every_character_comes_up() -> io::Result<()> {
        for these in [ALL, CLEAR] {
            let text = characters(these, 5000)?;
            assert_eq!(text.len(), 5000);
            for byte in these {
                assert!(text.contains(char::from(*byte)));
            }
        }
        Ok(())
    }
}
