//! Traditional to simplified characters, for search only.
//!
//! Search keys and queries are both folded with this table, so either form
//! finds the other. The table is generated from the Unicode Han Database;
//! see `data/search-variants.txt` for its source and licence.

use std::collections::HashMap;
use std::sync::LazyLock;

static TABLE: LazyLock<HashMap<char, char>> = LazyLock::new(|| {
    let mut table = HashMap::new();
    for line in include_str!("../data/search-variants.txt").lines() {
        if line.starts_with('#') {
            continue;
        }
        let mut chars = line.chars();
        while let (Some(from), Some(to)) = (chars.next(), chars.next()) {
            table.insert(from, to);
        }
    }
    table
});

pub(crate) fn simplified(ch: char) -> char {
    if ch.is_ascii() {
        return ch;
    }
    TABLE.get(&ch).copied().unwrap_or(ch)
}

#[cfg(test)]
mod tests {
    use super::simplified;

    fn fold(text: &str) -> String {
        text.chars().map(simplified).collect()
    }

    #[test]
    fn traditional_characters_fold_to_their_simplified_forms() {
        assert_eq!(fold("霧港燈塔"), "雾港灯塔");
        assert_eq!(fold("臺灣麵館裏"), "台湾面馆里");
        // Simplified text and other scripts stay as they are.
        assert_eq!(fold("雾港 abc 123 みなと"), "雾港 abc 123 みなと");
    }
}
