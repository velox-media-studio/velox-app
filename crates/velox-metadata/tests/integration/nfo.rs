use encoding_rs::GB18030;
use velox_metadata::{parse_nfo_bytes, parse_nfo_documents, parse_nfo_xml, NfoError, NfoRootKind};

#[test]
fn parses_common_movie_fields_and_converts() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
    <movie>
        <title>Fictional & Unescaped < Title</title>
        <originaltitle>Original Fictional</originaltitle>
        <sorttitle>Fictional, The</sorttitle>
        <plot>A small plot with & and 2 < 3.</plot>
        <year>2021</year>
        <premiered>2021-03-04</premiered>
        <runtime>95 min</runtime>
        <rating>7.4</rating>
        <genre>Action / Adventure</genre>
        <genre>Drama</genre>
        <uniqueid type="tmdb" default="true">12345</uniqueid>
        <uniqueid type="imdb">tt7654321</uniqueid>
        <actor><name>Actor One</name><role>Hero</role><order>1</order></actor>
        <actor><name>Actor Two</name><role>Sidekick</role></actor>
        <director>Director One</director>
        <credits>Writer One</credits>
        <writer>Writer Two</writer>
    </movie>"#;
    let meta = parse_nfo_xml(xml).unwrap();
    assert_eq!(meta.kind, Some(NfoRootKind::Movie));
    assert_eq!(meta.title.as_deref(), Some("Fictional & Unescaped < Title"));
    assert_eq!(meta.original_title.as_deref(), Some("Original Fictional"));
    assert_eq!(meta.sort_title.as_deref(), Some("Fictional, The"));
    assert_eq!(meta.plot.as_deref(), Some("A small plot with & and 2 < 3."));
    assert_eq!(meta.year, Some(2021));
    assert_eq!(meta.premiered.as_deref(), Some("2021-03-04"));
    assert_eq!(meta.runtime_minutes, Some(95));
    assert!((meta.rating.unwrap() - 7.4).abs() < 0.001);
    assert_eq!(meta.genres, vec!["Action", "Adventure", "Drama"]);
    assert_eq!(meta.tmdb_id, Some(12345));
    assert_eq!(meta.imdb_id.as_deref(), Some("tt7654321"));
    assert_eq!(meta.actors.len(), 2);
    assert_eq!(meta.actors[0].name, "Actor One");
    assert_eq!(meta.actors[0].role.as_deref(), Some("Hero"));
    assert_eq!(meta.actors[0].order, Some(1));
    assert_eq!(meta.actors[1].order, None);
    assert_eq!(meta.directors, vec!["Director One"]);
    assert_eq!(meta.writers, vec!["Writer One", "Writer Two"]);

    let scrape = meta.to_movie_scrape();
    assert_eq!(scrape.title, "Fictional & Unescaped < Title");
    assert_eq!(scrape.original_title.as_deref(), Some("Original Fictional"));
    assert_eq!(scrape.sort_title.as_deref(), Some("Fictional, The"));
    assert_eq!(scrape.year, Some(2021));
    assert_eq!(scrape.runtime_ms, Some(95 * 60_000));
    assert!((scrape.rating.unwrap() - 7.4).abs() < 0.001);
    assert_eq!(scrape.tmdb_id, Some(12345));
    assert_eq!(scrape.imdb_id.as_deref(), Some("tt7654321"));
    assert_eq!(scrape.genres, vec!["Action", "Adventure", "Drama"]);
    let cast: Vec<_> = scrape
        .people
        .iter()
        .filter(|person| person.role == "cast")
        .collect();
    assert_eq!(cast.len(), 2);
    assert_eq!(cast[0].character.as_deref(), Some("Hero"));
    assert_eq!(cast[0].order, 1);
    assert_eq!(cast[1].order, 1);
    let crew: Vec<_> = scrape
        .people
        .iter()
        .filter(|person| person.role == "crew")
        .collect();
    assert_eq!(crew.len(), 3);
    assert!(crew
        .iter()
        .any(|person| person.name == "Director One"
            && person.department.as_deref() == Some("Directing")));
    assert!(crew.iter().any(
        |person| person.name == "Writer Two" && person.department.as_deref() == Some("Writing")
    ));
    assert!(scrape.images.is_empty());
}

#[test]
fn parses_old_and_new_rating_forms() {
    let old = parse_nfo_xml("<movie><title>Old</title><rating>8.1</rating></movie>").unwrap();
    assert!((old.rating.unwrap() - 8.1).abs() < 0.001);
    let new = parse_nfo_xml(
        r#"<movie><title>New</title><ratings>
        <rating name="themoviedb" max="10"><value>6.5</value></rating>
        <rating name="imdb" max="10"><value>7.8</value></rating>
        </ratings></movie>"#,
    )
    .unwrap();
    assert!((new.rating.unwrap() - 7.8).abs() < 0.001);
    let reverse = parse_nfo_xml(
        r#"<movie><title>New</title><ratings>
        <rating name="imdb"><value>7.9</value></rating>
        <rating name="themoviedb"><value>6.5</value></rating>
        </ratings></movie>"#,
    )
    .unwrap();
    assert!((reverse.rating.unwrap() - 7.9).abs() < 0.001);
}

#[test]
fn parses_multiple_episode_documents_in_one_file() {
    let xml = r#"
    <episodedetails>
        <title>Episode One</title>
        <season>1</season>
        <episode>1</episode>
        <plot>First plot.</plot>
        <runtime>42</runtime>
        <rating>8.0</rating>
        <uniqueid type="tmdb">501</uniqueid>
    </episodedetails>
    <episodedetails>
        <title>Episode Two</title>
        <season>2</season>
        <episode>3</episode>
        <uniqueid type="tmdb">502</uniqueid>
    </episodedetails>"#;
    let docs = parse_nfo_documents(xml).unwrap();
    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0].title.as_deref(), Some("Episode One"));
    assert_eq!(docs[0].season, Some(1));
    assert_eq!(docs[0].episode, Some(1));
    assert_eq!(docs[0].tmdb_id, Some(501));
    assert_eq!(docs[1].title.as_deref(), Some("Episode Two"));
    assert_eq!(docs[1].season, Some(2));
    assert_eq!(docs[1].episode, Some(3));
    assert_eq!(docs[1].kind, Some(NfoRootKind::Episode));
    let first = parse_nfo_xml(xml).unwrap();
    assert_eq!(first.title.as_deref(), Some("Episode One"));
    let scrape = docs[0].to_episode_scrape(1);
    assert_eq!(scrape.episode_number, 1);
    assert_eq!(scrape.title, "Episode One");
    assert_eq!(scrape.runtime_ms, Some(42 * 60_000));
    assert_eq!(scrape.tmdb_id, Some(501));
    assert!(scrape.images.is_empty());
}

#[test]
fn parses_tvshow_and_season_roots() {
    let show = parse_nfo_xml(
        r#"<tvshow>
        <title>Fictional Show</title>
        <originaltitle>Original Show Name</originaltitle>
        <year>2012</year>
        <plot>Show plot.</plot>
        <rating>7.1</rating>
        <genre>Mystery</genre>
        <uniqueid type="tmdb">888</uniqueid>
        <uniqueid type="imdb">tt9999999</uniqueid>
        <uniqueid type="tvdb">4444</uniqueid>
        <director>Show Director</director>
        </tvshow>"#,
    )
    .unwrap();
    assert_eq!(show.kind, Some(NfoRootKind::Show));
    assert_eq!(show.tvdb_id, Some(4444));
    let scrape = show.to_show_scrape();
    assert_eq!(scrape.title, "Fictional Show");
    assert_eq!(scrape.original_title.as_deref(), Some("Original Show Name"));
    assert_eq!(scrape.year, Some(2012));
    assert_eq!(scrape.tmdb_id, Some(888));
    assert_eq!(scrape.imdb_id.as_deref(), Some("tt9999999"));

    let season = parse_nfo_xml(
        r#"<season>
        <seasonnumber>2</seasonnumber>
        <title>Season Two</title>
        <plot>Season plot.</plot>
        </season>"#,
    )
    .unwrap();
    assert_eq!(season.kind, Some(NfoRootKind::Season));
    assert_eq!(season.season, Some(2));
    assert_eq!(season.season_name.as_deref(), Some("Season Two"));
    let scrape = season.to_season_scrape(2);
    assert_eq!(scrape.season_number, 2);
    assert_eq!(scrape.title.as_deref(), Some("Season Two"));
    assert_eq!(scrape.overview.as_deref(), Some("Season plot."));
}

#[test]
fn parses_url_only_and_xml_with_trailing_url() {
    let movie = parse_nfo_xml("https://www.themoviedb.org/movie/9999998\n").unwrap();
    assert_eq!(movie.tmdb_id, Some(9999998));
    assert_eq!(movie.kind, Some(NfoRootKind::Movie));
    assert!(movie.title.is_none());

    let episode =
        parse_nfo_xml("https://www.themoviedb.org/tv/9999999/season/1/episode/2?language=zh-CN")
            .unwrap();
    assert_eq!(episode.tmdb_id, None);
    assert_eq!(episode.show_tmdb_id, Some(9999999));
    assert_eq!(episode.season, Some(1));
    assert_eq!(episode.episode, Some(2));
    assert_eq!(episode.kind, Some(NfoRootKind::Episode));

    let imdb = parse_nfo_xml("https://www.imdb.com/title/tt0000000/").unwrap();
    assert_eq!(imdb.imdb_id.as_deref(), Some("tt0000000"));

    let tvdb = parse_nfo_xml("https://thetvdb.com/?id=777&tab=series").unwrap();
    assert_eq!(tvdb.tvdb_id, Some(777));

    let combined = parse_nfo_xml(
        "<movie><title>Trailing URL</title><year>1999</year></movie>\nhttps://www.themoviedb.org/movie/700",
    )
    .unwrap();
    assert_eq!(combined.title.as_deref(), Some("Trailing URL"));
    assert_eq!(combined.year, Some(1999));
    assert_eq!(combined.tmdb_id, Some(700));

    let combined_no_space = parse_nfo_documents(
        "<movie><title>No Space</title></movie>https://www.imdb.com/title/tt1111111/",
    )
    .unwrap();
    assert_eq!(combined_no_space[0].imdb_id.as_deref(), Some("tt1111111"));
}

fn encode_utf16(text: &str, little: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for unit in text.encode_utf16() {
        if little {
            out.extend_from_slice(&unit.to_le_bytes());
        } else {
            out.extend_from_slice(&unit.to_be_bytes());
        }
    }
    out
}

#[test]
fn decodes_utf8_bom_utf16_gb18030_and_declared_encodings() {
    let text = "<movie><title>中文标题</title><plot>简介 & 测试</plot></movie>";

    let mut utf8 = vec![0xEF, 0xBB, 0xBF];
    utf8.extend_from_slice(text.as_bytes());
    let meta = parse_nfo_bytes(&utf8).unwrap();
    assert_eq!(meta[0].title.as_deref(), Some("中文标题"));
    assert_eq!(meta[0].plot.as_deref(), Some("简介 & 测试"));

    let mut utf16le = vec![0xFF, 0xFE];
    utf16le.extend(encode_utf16(text, true));
    let meta = parse_nfo_bytes(&utf16le).unwrap();
    assert_eq!(meta[0].title.as_deref(), Some("中文标题"));

    let mut utf16be = vec![0xFE, 0xFF];
    utf16be.extend(encode_utf16(text, false));
    let meta = parse_nfo_bytes(&utf16be).unwrap();
    assert_eq!(meta[0].title.as_deref(), Some("中文标题"));

    let mut utf16le_no_bom = encode_utf16(text, true);
    let meta = parse_nfo_bytes(&utf16le_no_bom).unwrap();
    assert_eq!(meta[0].title.as_deref(), Some("中文标题"));
    utf16le_no_bom.clear();

    let gb = String::from(
        "<?xml version=\"1.0\" encoding=\"GB18030\"?><movie><title>中文标题</title><plot>简介 & 测试</plot></movie>",
    );
    let (encoded, _, had_errors) = GB18030.encode(&gb);
    assert!(!had_errors);
    let meta = parse_nfo_bytes(encoded.as_ref()).unwrap();
    assert_eq!(meta[0].title.as_deref(), Some("中文标题"));
    assert_eq!(meta[0].plot.as_deref(), Some("简介 & 测试"));

    let declared_utf8 =
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><movie><title>编码</title></movie>";
    let meta = parse_nfo_bytes(declared_utf8.as_bytes()).unwrap();
    assert_eq!(meta[0].title.as_deref(), Some("编码"));

    let gbk = "<?xml version=\"1.0\" encoding=\"gbk\"?><movie><title>标题</title></movie>";
    let (encoded, _, _) = GB18030.encode(gbk);
    let meta = parse_nfo_bytes(encoded.as_ref()).unwrap();
    assert_eq!(meta[0].title.as_deref(), Some("标题"));
}

#[test]
fn malformed_and_unsupported_inputs_return_errors_without_panicking() {
    assert!(matches!(parse_nfo_bytes(&[]), Err(NfoError::Empty)));
    assert!(parse_nfo_xml("   ").is_err());
    assert!(parse_nfo_xml("just some plain text").is_err());
    let unsupported =
        b"<?xml version=\"1.0\" encoding=\"x-unknown-encoding\"?><movie><title>A</title></movie>";
    assert!(matches!(
        parse_nfo_bytes(unsupported),
        Err(NfoError::Encoding)
    ));
    let malformed = parse_nfo_xml("<movie><title>Unclosed Title<year>2020</year>");
    assert!(malformed.is_ok(), "small XML errors should be tolerated");
    let garbage = parse_nfo_xml("<<<<>>>>");
    assert!(garbage.is_err());
}

#[test]
fn missing_fields_stay_empty() {
    let meta = parse_nfo_xml("<movie></movie>").unwrap();
    assert_eq!(meta.kind, Some(NfoRootKind::Movie));
    assert!(meta.title.is_none());
    assert!(meta.original_title.is_none());
    assert!(meta.plot.is_none());
    assert!(meta.year.is_none());
    assert!(meta.runtime_minutes.is_none());
    assert!(meta.rating.is_none());
    assert!(meta.genres.is_empty());
    assert!(meta.tmdb_id.is_none());
    assert!(meta.imdb_id.is_none());
    assert!(meta.actors.is_empty());
    assert!(meta.directors.is_empty());
    assert!(meta.writers.is_empty());
    let scrape = meta.to_show_scrape();
    assert_eq!(scrape.title, "");
    assert!(scrape.original_title.is_none());
    assert!(scrape.overview.is_none());
    assert!(scrape.year.is_none());
    assert!(scrape.rating.is_none());
    assert!(scrape.genres.is_empty());
    assert!(scrape.people.is_empty());
    assert!(scrape.images.is_empty());
}

#[test]
fn imdbid_and_imdb_accept_only_tt_digits() {
    let bad = parse_nfo_xml(
        "<movie><title>X</title><imdbid>not-an-id</imdbid><imdb>tt12x</imdb></movie>",
    )
    .unwrap();
    assert_eq!(bad.imdb_id, None);
    let good = parse_nfo_xml("<movie><title>X</title><imdbid>tt1234567</imdbid></movie>").unwrap();
    assert_eq!(good.imdb_id.as_deref(), Some("tt1234567"));
    let good_imdb = parse_nfo_xml("<movie><title>X</title><imdb>tt7654321</imdb></movie>").unwrap();
    assert_eq!(good_imdb.imdb_id.as_deref(), Some("tt7654321"));
    let lowercase =
        parse_nfo_xml("<movie><title>X</title><imdbid>TT1234567</imdbid></movie>").unwrap();
    assert_eq!(lowercase.imdb_id, None);
}

#[test]
fn named_entities_in_text_are_decoded() {
    let xml = r#"<movie>
        <title>Alpha &amp; Beta &lt;Classic&gt;</title>
        <plot>Say &quot;hi&quot; &apos;now&apos;</plot>
    </movie>"#;
    let meta = parse_nfo_xml(xml).unwrap();
    assert_eq!(meta.title.as_deref(), Some("Alpha & Beta <Classic>"));
    assert_eq!(meta.plot.as_deref(), Some("Say \"hi\" 'now'"));
}

#[test]
fn numeric_character_references_are_decoded() {
    let xml = r#"<movie>
        <title>&#x4E2D;&#20013; Title</title>
        <plot>A&#x20;B &#65;</plot>
    </movie>"#;
    let meta = parse_nfo_xml(xml).unwrap();
    assert_eq!(meta.title.as_deref(), Some("中中 Title"));
    assert_eq!(meta.plot.as_deref(), Some("A B A"));
}

#[test]
fn adjacent_and_padded_entities_keep_their_order_and_trim_outside() {
    let xml = r#"<movie>
        <title>   &amp;&lt;&gt;   </title>
        <plot>Fish &amp; Chips &#x4E2D;&#x6587; end</plot>
    </movie>"#;
    let meta = parse_nfo_xml(xml).unwrap();
    assert_eq!(meta.title.as_deref(), Some("&<>"));
    assert_eq!(meta.plot.as_deref(), Some("Fish & Chips 中文 end"));
}

#[test]
fn cdata_and_entities_mix_inside_one_field() {
    let xml = r#"<movie>
        <plot>Alpha &amp; <![CDATA[<Beta> & "friends"]]> &#x4E2D;</plot>
    </movie>"#;
    let meta = parse_nfo_xml(xml).unwrap();
    assert_eq!(
        meta.plot.as_deref(),
        Some("Alpha & <Beta> & \"friends\" 中")
    );
}

#[test]
fn unknown_or_broken_entities_are_kept_as_literal_text() {
    let xml = r#"<movie>
        <plot>Fish &nbsp; chips &foo; and &#xZZ; stay</plot>
    </movie>"#;
    let meta = parse_nfo_xml(xml).unwrap();
    assert_eq!(
        meta.plot.as_deref(),
        Some("Fish &nbsp; chips &foo; and &#xZZ; stay")
    );
}

#[test]
fn line_breaks_inside_a_field_are_kept() {
    let xml = "<movie>\n  <title>\n    Alpha &amp;\n    Beta\n  </title>\n  \
               <plot>One\r\nTwo &#20013;\r\n<![CDATA[Three\nFour]]>\n&amp;\nFive</plot>\n</movie>";
    let meta = parse_nfo_xml(xml).unwrap();
    assert_eq!(meta.title.as_deref(), Some("Alpha &\n    Beta"));
    assert_eq!(
        meta.plot.as_deref(),
        Some("One\r\nTwo 中\r\nThree\nFour\n&\nFive")
    );
}
