use velox_metadata::parse_folder;
use velox_model::library::FolderKind;

fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

fn random_token(state: &mut u64, alphabet: &[char], max_len: usize) -> String {
    let n = (xorshift64(state) as usize % max_len) + 1;
    let mut s = String::new();
    for _ in 0..n {
        let idx = xorshift64(state) as usize % alphabet.len();
        s.push(alphabet[idx]);
    }
    s
}

fn random_strings_keep_count_and_do_not_panic(total: usize, small_len: usize) {
    let cjk: Vec<char> = "中文繁简体日文かなカナ한글ACG剧场版第集话季"
        .chars()
        .collect();
    let emoji: Vec<char> = "😀🔥🎬🎞️🌊⭐️🏝️🀄️👨‍👩‍👧‍👦".chars().collect();
    let rtl: Vec<char> = "مرحبا بالعالم שלום עולם".chars().collect();
    let zero: Vec<char> = vec![
        '\u{200b}', '\u{200c}', '\u{200d}', '\u{feff}', ' ', '.', '_', '-', '[', ']', '(', ')',
        '#', '|',
    ];
    let latin: Vec<char> = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._-[] "
        .chars()
        .collect();

    let long_name = format!("{}.mkv", "超长名字测试".repeat(350));
    assert!(long_name.len() > 4096);

    let mut state: u64 = 0x9e3779b97f4a7c15;
    let mut names: Vec<String> = Vec::with_capacity(total);
    for i in 0..total as u64 {
        let name = match i % 1000 {
            0 => long_name.clone(),
            1 => String::new(),
            2 => ".mkv".to_owned(),
            3 => ".mp4".to_owned(),
            4 => "....".to_owned(),
            5 => format!("{}.mkv", random_token(&mut state, &emoji, 8)),
            6 => format!("{}.mkv", random_token(&mut state, &rtl, 8)),
            7 => format!("{}.mkv", random_token(&mut state, &zero, 12)),
            8 => format!("{}.mkv", random_token(&mut state, &cjk, 10)),
            _ => {
                let alphabet = match i % 4 {
                    0 => &latin,
                    1 => &cjk,
                    2 => &emoji,
                    _ => &zero,
                };
                let base = random_token(&mut state, alphabet, 16);
                let ext = match i % 3 {
                    0 => "mkv",
                    1 => "mp4",
                    _ => "mkv ",
                };
                format!("{base}.{ext}")
            }
        };
        names.push(name);
    }
    let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    let parsed = parse_folder("", &refs, FolderKind::Auto);
    assert_eq!(parsed.len(), refs.len());
    let small = &refs[..small_len.min(refs.len())];
    assert_eq!(parse_folder("", small, FolderKind::Show).len(), small.len());
    assert_eq!(
        parse_folder("", small, FolderKind::Movie).len(),
        small.len()
    );
}

#[test]
fn random_strings_smoke_keep_count_and_do_not_panic() {
    random_strings_keep_count_and_do_not_panic(2_000, 200);
}

#[test]
#[ignore]
fn hundred_thousand_random_strings_keep_count_and_do_not_panic() {
    random_strings_keep_count_and_do_not_panic(100_000, 1_000);
}
