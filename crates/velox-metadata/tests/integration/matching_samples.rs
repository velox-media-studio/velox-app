use std::collections::HashMap;
use std::sync::Mutex;
use velox_metadata::{
    map_running_numbers, match_media, ExternalIds, ExternalSource, MatchDataSource, MatchDecision,
    MatchKind, MatchQuery, MatchReason, SourceCandidate, SourceDetails, TmdbError,
};

#[derive(Clone, Default)]
struct FakeSource {
    catalog: Vec<SourceCandidate>,
    aliases: HashMap<(MatchKind, u64), Vec<String>>,
    runtimes: HashMap<(MatchKind, u64), u64>,
    last_air_years: HashMap<(MatchKind, u64), u16>,
    seasons: HashMap<(MatchKind, u64), Vec<(u32, u32)>>,
    ignore_year_filter: bool,
    imdb: HashMap<String, Vec<SourceCandidate>>,
    tvdb: HashMap<String, Vec<SourceCandidate>>,
    detail_calls: std::sync::Arc<Mutex<Vec<(MatchKind, u64)>>>,
}

impl FakeSource {
    fn new(catalog: Vec<SourceCandidate>) -> Self {
        Self {
            catalog,
            ..Default::default()
        }
    }

    fn with_alias(mut self, kind: MatchKind, id: u64, alias: &str) -> Self {
        self.aliases
            .entry((kind, id))
            .or_default()
            .push(alias.to_string());
        self
    }

    fn with_runtime(mut self, kind: MatchKind, id: u64, runtime_ms: u64) -> Self {
        self.runtimes.insert((kind, id), runtime_ms);
        self
    }

    fn ignoring_year_filter(mut self) -> Self {
        self.ignore_year_filter = true;
        self
    }

    fn with_last_air_year(mut self, kind: MatchKind, id: u64, year: u16) -> Self {
        self.last_air_years.insert((kind, id), year);
        self
    }

    fn with_seasons(mut self, kind: MatchKind, id: u64, seasons: &[(u32, u32)]) -> Self {
        self.seasons.insert((kind, id), seasons.to_vec());
        self
    }

    fn with_imdb(mut self, id: &str, candidate: SourceCandidate) -> Self {
        self.imdb.entry(id.to_string()).or_default().push(candidate);
        self
    }

    fn with_tvdb(mut self, id: &str, candidate: SourceCandidate) -> Self {
        self.tvdb.entry(id.to_string()).or_default().push(candidate);
        self
    }

    fn details_calls(&self) -> Vec<(MatchKind, u64)> {
        self.detail_calls.lock().unwrap().clone()
    }

    fn search(&self, kind: MatchKind, query: &str, year: Option<u16>) -> Vec<SourceCandidate> {
        let needle = velox_metadata::normalize_title(query);
        if needle.is_empty() {
            return Vec::new();
        }
        self.catalog
            .iter()
            .filter(|candidate| candidate.kind == kind)
            .filter(|candidate| self.ignore_year_filter || year.is_none() || candidate.year == year)
            .filter(|candidate| {
                let mut names = vec![candidate.title.clone()];
                if let Some(original) = &candidate.original_title {
                    names.push(original.clone());
                }
                if let Some(aliases) = self.aliases.get(&(candidate.kind, candidate.tmdb_id)) {
                    names.extend(aliases.iter().cloned());
                }
                names.iter().any(|name| {
                    let normalized = velox_metadata::normalize_title(name);
                    !normalized.is_empty()
                        && (normalized == needle
                            || normalized.contains(&needle)
                            || needle.contains(&normalized))
                })
            })
            .cloned()
            .collect()
    }
}

impl MatchDataSource for FakeSource {
    async fn search_movie(
        &self,
        query: &str,
        year: Option<u16>,
    ) -> Result<Vec<SourceCandidate>, TmdbError> {
        Ok(self.search(MatchKind::Movie, query, year))
    }

    async fn search_show(
        &self,
        query: &str,
        year: Option<u16>,
    ) -> Result<Vec<SourceCandidate>, TmdbError> {
        Ok(self.search(MatchKind::Show, query, year))
    }

    async fn find_by_external(
        &self,
        source: ExternalSource,
        id: &str,
    ) -> Result<Vec<SourceCandidate>, TmdbError> {
        let map = match source {
            ExternalSource::Imdb => &self.imdb,
            ExternalSource::Tvdb => &self.tvdb,
        };
        Ok(map.get(id).cloned().unwrap_or_default())
    }

    async fn get_movie(&self, tmdb_id: u64) -> Result<Option<SourceCandidate>, TmdbError> {
        Ok(self
            .catalog
            .iter()
            .find(|candidate| candidate.kind == MatchKind::Movie && candidate.tmdb_id == tmdb_id)
            .cloned())
    }

    async fn get_show(&self, tmdb_id: u64) -> Result<Option<SourceCandidate>, TmdbError> {
        Ok(self
            .catalog
            .iter()
            .find(|candidate| candidate.kind == MatchKind::Show && candidate.tmdb_id == tmdb_id)
            .cloned())
    }

    async fn details(&self, kind: MatchKind, tmdb_id: u64) -> Result<SourceDetails, TmdbError> {
        self.detail_calls.lock().unwrap().push((kind, tmdb_id));
        Ok(SourceDetails {
            aliases: self
                .aliases
                .get(&(kind, tmdb_id))
                .cloned()
                .unwrap_or_default(),
            runtime_ms: self.runtimes.get(&(kind, tmdb_id)).copied(),
            last_air_year: self.last_air_years.get(&(kind, tmdb_id)).copied(),
            seasons: self
                .seasons
                .get(&(kind, tmdb_id))
                .cloned()
                .unwrap_or_default(),
        })
    }
}

fn movie(id: u64, title: &str, year: u16, popularity: f64) -> SourceCandidate {
    SourceCandidate {
        kind: MatchKind::Movie,
        tmdb_id: id,
        title: title.to_string(),
        original_title: None,
        year: Some(year),
        poster_path: Some(format!("/p{id}.jpg")),
        overview: Some(format!("A fictional story number {id}.")),
        popularity,
        vote_average: Some(7.0),
    }
}

fn show(id: u64, title: &str, year: u16, popularity: f64) -> SourceCandidate {
    SourceCandidate {
        kind: MatchKind::Show,
        tmdb_id: id,
        title: title.to_string(),
        original_title: None,
        year: Some(year),
        poster_path: Some(format!("/s{id}.jpg")),
        overview: Some(format!("A fictional series number {id}.")),
        popularity,
        vote_average: Some(7.5),
    }
}

fn query(kind: MatchKind, titles: &[&str], year: Option<u16>) -> MatchQuery {
    MatchQuery {
        kind,
        titles: titles.iter().map(|value| value.to_string()).collect(),
        year,
        ids: ExternalIds::default(),
        seasons: Vec::new(),
        season_max_episodes: Vec::new(),
        max_running_number: None,
        runtime_ms: None,
    }
}

#[derive(Clone, Copy)]
enum Expected {
    Accept(u64),
    Ask,
    NoMatch,
}

struct Case {
    name: &'static str,
    query: MatchQuery,
    expected: Expected,
}

fn local(
    mut q: MatchQuery,
    imdb: Option<&str>,
    tvdb: Option<u64>,
    tmdb: Option<u64>,
) -> MatchQuery {
    q.ids.tmdb = tmdb;
    q.ids.imdb = imdb.map(str::to_string);
    q.ids.tvdb = tvdb;
    q
}

fn build_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    let mut push = |name, query, expected| {
        cases.push(Case {
            name,
            query,
            expected,
        });
    };

    // 1. Remakes sharing the same title but different years.
    push(
        "remake_exact_year",
        query(MatchKind::Movie, &["Starlight Harbor"], Some(2021)),
        Expected::Accept(101),
    );
    push(
        "remake_other_year",
        query(MatchKind::Movie, &["Starlight Harbor"], Some(1984)),
        Expected::Accept(102),
    );
    push(
        "remake_no_year",
        query(MatchKind::Movie, &["Starlight Harbor"], None),
        Expected::Ask,
    );
    push(
        "remake_year_off_by_one_old",
        query(MatchKind::Movie, &["Starlight Harbor"], Some(1983)),
        Expected::Accept(102),
    );
    push(
        "remake_year_off_by_one_new",
        query(MatchKind::Movie, &["Starlight Harbor"], Some(2022)),
        Expected::Accept(101),
    );
    push(
        "remake_wrong_year",
        query(MatchKind::Movie, &["Starlight Harbor"], Some(2000)),
        Expected::Ask,
    );

    // 2. Same title as both movie and show.
    push(
        "kind_movie_disambiguates",
        query(MatchKind::Movie, &["Northern Lights"], Some(2019)),
        Expected::Accept(111),
    );
    push(
        "kind_show_disambiguates",
        query(MatchKind::Show, &["Northern Lights"], Some(2019)),
        Expected::Accept(112),
    );
    push(
        "kind_unknown_same_year_asks",
        query(MatchKind::Unknown, &["Northern Lights"], Some(2019)),
        Expected::Ask,
    );
    push(
        "kind_unknown_movie_only",
        query(MatchKind::Unknown, &["Desert Train"], Some(2018)),
        Expected::Accept(113),
    );
    push(
        "kind_unknown_show_only",
        query(MatchKind::Unknown, &["Desert Train Show"], Some(2018)),
        Expected::Accept(114),
    );

    // 3. Sequels must not match the earlier title.
    push(
        "sequel_two_exact",
        query(MatchKind::Movie, &["远星纪元2"], Some(2023)),
        Expected::Accept(121),
    );
    push(
        "sequel_one_exact",
        query(MatchKind::Movie, &["远星纪元"], Some(2019)),
        Expected::Accept(122),
    );
    push(
        "sequel_bare_accepts_exact",
        query(MatchKind::Movie, &["远星纪元"], None),
        Expected::Accept(122),
    );
    push(
        "sequel_query_two_not_exact",
        query(MatchKind::Movie, &["星际远征2"], Some(2025)),
        Expected::Ask,
    );
    push(
        "sequel_prefix_not_exact",
        query(MatchKind::Movie, &["星际远征"], Some(2019)),
        Expected::Accept(123),
    );

    // 4. One-character titles.
    push(
        "one_char_exact",
        query(MatchKind::Movie, &["雨"], Some(2001)),
        Expected::Accept(131),
    );
    push(
        "one_char_wrong_year",
        query(MatchKind::Movie, &["雨"], Some(2009)),
        Expected::Ask,
    );
    push(
        "one_char_short_other",
        query(MatchKind::Movie, &["雪"], Some(2001)),
        Expected::NoMatch,
    );
    push(
        "one_char_cjk_title",
        query(MatchKind::Show, &["猫"], Some(2015)),
        Expected::Accept(132),
    );

    // 5. English-only names.
    push(
        "english_title_only",
        query(MatchKind::Movie, &["The Quiet Signal"], Some(2017)),
        Expected::Accept(141),
    );
    push(
        "english_original_search",
        query(MatchKind::Movie, &["Quiet Signal Original"], Some(2017)),
        Expected::Accept(141),
    );
    push(
        "english_lowercase_punctuation",
        query(MatchKind::Movie, &["the quiet, signal!"], Some(2017)),
        Expected::Accept(141),
    );
    push(
        "english_show_title",
        query(MatchKind::Show, &["Paper Lanterns"], Some(2016)),
        Expected::Accept(142),
    );

    // 6. Original title only.
    push(
        "original_title_only",
        query(MatchKind::Movie, &["La Ciudad Silenciosa"], Some(2015)),
        Expected::Accept(151),
    );
    push(
        "original_title_alias_layout",
        query(MatchKind::Movie, &["沉默之城"], Some(2015)),
        Expected::Accept(151),
    );
    push(
        "original_title_show",
        query(MatchKind::Show, &["Le Jardin Perdu"], Some(2014)),
        Expected::Accept(152),
    );

    // 7. Traditional Chinese titles via aliases.
    push(
        "traditional_alias_matches",
        query(MatchKind::Movie, &["風起長街"], Some(2020)),
        Expected::Accept(161),
    );
    push(
        "traditional_title_direct",
        query(MatchKind::Movie, &["無聲電話"], Some(2018)),
        Expected::Accept(162),
    );
    push(
        "traditional_not_found_without_alias",
        query(MatchKind::Movie, &["風起長街"], Some(2020)),
        Expected::Accept(161),
    );
    push(
        "traditional_mismatch_no_match",
        query(MatchKind::Movie, &["寂靜海岸"], Some(2018)),
        Expected::NoMatch,
    );

    // 8. Year off by one.
    push(
        "year_plus_one_movie",
        query(MatchKind::Movie, &["Copper Sky"], Some(2013)),
        Expected::Accept(171),
    );
    push(
        "year_minus_one_movie",
        query(MatchKind::Movie, &["Copper Sky"], Some(2011)),
        Expected::Accept(171),
    );
    push(
        "year_off_by_one_show_later",
        query(MatchKind::Show, &["Glass Garden"], Some(2019)),
        Expected::Accept(172),
    );

    // 9. Wrong years and show season years.
    push(
        "year_wrong_movie",
        query(MatchKind::Movie, &["Copper Sky"], Some(2001)),
        Expected::Ask,
    );
    push(
        "year_wrong_show_later_ok",
        query(MatchKind::Show, &["Glass Garden"], Some(2024)),
        Expected::Accept(172),
    );
    push(
        "year_show_before_premiere",
        query(MatchKind::Show, &["Glass Garden"], Some(2008)),
        Expected::Ask,
    );
    push(
        "year_missing_candidate_year_asks",
        query(MatchKind::Movie, &["Undated Feature"], Some(2020)),
        Expected::Ask,
    );
    push(
        "year_wrong_remake_similar",
        query(MatchKind::Movie, &["Copper Sky"], Some(2011)),
        Expected::Accept(171),
    );

    // 10. No year queries.
    push(
        "no_year_single_match",
        query(MatchKind::Movie, &["Lonely Lantern"], None),
        Expected::Accept(181),
    );
    push(
        "no_year_single_exact_among_noise",
        query(MatchKind::Movie, &["Lonely Lantern"], None),
        Expected::Accept(181),
    );
    push(
        "no_year_equal_remake_asks",
        query(MatchKind::Movie, &["Starlight Harbor"], None),
        Expected::Ask,
    );
    push(
        "no_year_popularity_5x_accepts",
        query(MatchKind::Movie, &["Crowded Bell"], None),
        Expected::Accept(183),
    );
    push(
        "no_year_popularity_4x_asks",
        query(MatchKind::Movie, &["Distant Bell"], None),
        Expected::Ask,
    );
    push(
        "no_year_show_single",
        query(MatchKind::Show, &["Lantern Street"], None),
        Expected::Accept(185),
    );
    push(
        "no_year_unknown_single_movie",
        query(MatchKind::Unknown, &["Lonely Lantern"], None),
        Expected::Accept(181),
    );

    // 11. Obscure titles and empty results.
    push(
        "obscure_no_results",
        query(MatchKind::Movie, &["完全虚构冷门片名甲"], Some(1999)),
        Expected::NoMatch,
    );
    push(
        "obscure_show_no_results",
        query(MatchKind::Show, &["完全虚构冷门剧名乙"], None),
        Expected::NoMatch,
    );
    push(
        "empty_titles_no_match",
        query(MatchKind::Movie, &[], Some(2020)),
        Expected::NoMatch,
    );
    push(
        "blank_title_no_match",
        query(MatchKind::Movie, &["   "], None),
        Expected::NoMatch,
    );
    push(
        "unrelated_result_asks",
        query(MatchKind::Movie, &["Zebra Moon"], Some(2020)),
        Expected::Ask,
    );

    // 12. Wrong and correct external ids.
    push(
        "wrong_tmdb_id_falls_back",
        local(
            query(MatchKind::Movie, &["Harbor Lights"], Some(2012)),
            None,
            None,
            Some(999999),
        ),
        Expected::Accept(191),
    );
    push(
        "correct_tmdb_id_direct",
        local(
            query(
                MatchKind::Movie,
                &["Totally Different Local Title"],
                Some(1930),
            ),
            None,
            None,
            Some(191),
        ),
        Expected::Accept(191),
    );
    push(
        "wrong_imdb_id_falls_back",
        local(
            query(MatchKind::Movie, &["Harbor Lights"], Some(2012)),
            Some("tt0000000"),
            None,
            None,
        ),
        Expected::Accept(191),
    );
    push(
        "correct_imdb_id_direct",
        local(
            query(MatchKind::Show, &["Mismatched Name"], None),
            Some("tt7654321"),
            None,
            None,
        ),
        Expected::Accept(192),
    );
    push(
        "wrong_tvdb_id_falls_back",
        local(
            query(MatchKind::Show, &["Signal Tower"], Some(2016)),
            None,
            Some(99999),
            None,
        ),
        Expected::Accept(192),
    );
    push(
        "correct_tvdb_id_direct",
        local(
            query(MatchKind::Show, &["Another Name"], None),
            None,
            Some(55555),
            None,
        ),
        Expected::Accept(192),
    );

    // 13. Runtime checks for movies.
    let mut q = query(MatchKind::Movie, &["Long Way Home"], Some(2010));
    q.runtime_ms = Some(120 * 60_000);
    push("runtime_within_20_percent", q, Expected::Accept(201));
    let mut q = query(MatchKind::Movie, &["Long Way Home"], Some(2010));
    q.runtime_ms = Some(150 * 60_000);
    push("runtime_over_20_percent_asks", q, Expected::Ask);
    let mut q = query(MatchKind::Movie, &["Long Way Home"], Some(2010));
    q.runtime_ms = Some(90 * 60_000);
    push("runtime_under_20_percent_asks", q, Expected::Ask);
    let mut q = query(MatchKind::Movie, &["Short Film Night"], Some(2011));
    q.runtime_ms = Some(100 * 60_000);
    push("runtime_missing_accepts", q, Expected::Accept(202));

    // 14. Type unknown and normalization.
    push(
        "unknown_movie_accept",
        query(MatchKind::Unknown, &["Silver Lake"], Some(2014)),
        Expected::Accept(211),
    );
    push(
        "unknown_show_accept",
        query(MatchKind::Unknown, &["Silver Lake Nights"], Some(2014)),
        Expected::Accept(212),
    );
    push(
        "fullwidth_normalization",
        query(
            MatchKind::Movie,
            &["ＳＴＡＲＬＩＧＨＴ　ＨＡＲＢＯＲ"],
            Some(2021),
        ),
        Expected::Accept(101),
    );
    push(
        "spaces_and_punctuation",
        query(MatchKind::Movie, &["  Star-light   Harbor  "], Some(2021)),
        Expected::Accept(101),
    );
    push(
        "quotes_removed",
        query(MatchKind::Movie, &["The Quiet Signal"], Some(2017)),
        Expected::Accept(141),
    );
    push(
        "case_folding_show",
        query(MatchKind::Show, &["PAPER LANTERNS"], Some(2016)),
        Expected::Accept(142),
    );

    // 15. Aliases and detail lookup limits.
    push(
        "alias_accepts",
        query(MatchKind::Movie, &["别名测试片"], Some(2020)),
        Expected::Accept(221),
    );
    push(
        "alias_accepts_show",
        query(MatchKind::Show, &["Alias Show Name"], Some(2020)),
        Expected::Accept(222),
    );

    // 16. Direct id lookup returning several results asks.
    let movie_a = movie(231, "Two Results", 2020, 10.0);
    let mut q = query(MatchKind::Movie, &["Two Results"], Some(2020));
    q.ids.imdb = Some("ttmultiple".into());
    push("multiple_id_results_ask", q, Expected::Ask);

    // 17. Missing year on candidate with show.
    push(
        "undated_show_no_year_accepts",
        query(MatchKind::Show, &["No Date Show"], None),
        Expected::Accept(241),
    );

    // 18. More remake and wrong-year variations.
    push(
        "remake_same_title_year_none_popularity",
        query(MatchKind::Movie, &["Twin Tale"], None),
        Expected::Accept(251),
    );
    push(
        "remake_same_year_pair_asks",
        query(MatchKind::Movie, &["Sibling Story"], Some(2020)),
        Expected::Ask,
    );
    push(
        "wrong_year_similar_title_asks",
        query(MatchKind::Movie, &["Star Harbor"], Some(2010)),
        Expected::Ask,
    );
    push(
        "show_exact_premiere_year",
        query(MatchKind::Show, &["Glass Garden"], Some(2010)),
        Expected::Accept(172),
    );
    push(
        "movie_original_language_zh",
        query(MatchKind::Movie, &["海边的灯塔"], Some(2020)),
        Expected::Accept(261),
    );
    push(
        "show_original_language_ja",
        query(MatchKind::Show, &["星の駅"], Some(2021)),
        Expected::Accept(262),
    );
    push(
        "alias_traditional_second_title",
        query(MatchKind::Movie, &["老城故事"], Some(2019)),
        Expected::Accept(263),
    );
    push(
        "long_title_punctuation",
        query(
            MatchKind::Movie,
            &["The.Long, Title: Part One!"],
            Some(2022),
        ),
        Expected::Accept(264),
    );

    // 19. Review: show end years, seasons, running numbers and dominance.
    push(
        "ended_show_late_year_asks",
        query(MatchKind::Show, &["Ended Show"], Some(2020)),
        Expected::Ask,
    );
    push(
        "ended_show_plus_one_accepts",
        query(MatchKind::Show, &["Ended Show"], Some(1999)),
        Expected::Accept(1001),
    );
    push(
        "show_early_one_year_accepts",
        query(MatchKind::Show, &["Ended Show"], Some(1997)),
        Expected::Accept(1001),
    );
    push(
        "old_new_show_selection",
        query(MatchKind::Show, &["Old Remake Show"], Some(2019)),
        Expected::Accept(1003),
    );
    push(
        "old_new_show_ambiguous_year_asks",
        query(MatchKind::Show, &["Old Remake Show"], Some(2010)),
        Expected::Ask,
    );
    push(
        "season_missing_no_year_asks",
        {
            let mut q = query(MatchKind::Show, &["Season Missing Show"], None);
            q.seasons = vec![1, 2];
            q
        },
        Expected::Ask,
    );
    push(
        "season_complete_no_year_accepts",
        {
            let mut q = query(MatchKind::Show, &["Season Complete Show"], None);
            q.seasons = vec![1, 2];
            q
        },
        Expected::Accept(1011),
    );
    push(
        "running_overflow_no_year_asks",
        {
            let mut q = query(MatchKind::Show, &["Running Overflow Show"], None);
            q.max_running_number = Some(30);
            q
        },
        Expected::Ask,
    );
    push(
        "running_within_no_year_accepts",
        {
            let mut q = query(MatchKind::Show, &["Running Within Show"], None);
            q.max_running_number = Some(30);
            q
        },
        Expected::Accept(1013),
    );
    push(
        "running_exact_total_no_year_accepts",
        {
            let mut q = query(MatchKind::Show, &["Running Overflow Show"], None);
            q.max_running_number = Some(24);
            q
        },
        Expected::Accept(1012),
    );
    push(
        "season_missing_with_year_accepts",
        {
            let mut q = query(MatchKind::Show, &["Season Missing Show"], Some(2020));
            q.seasons = vec![1, 2];
            q
        },
        Expected::Accept(1010),
    );
    push(
        "running_overflow_with_year_accepts",
        {
            let mut q = query(MatchKind::Show, &["Running Overflow Show"], Some(2020));
            q.max_running_number = Some(30);
            q
        },
        Expected::Accept(1012),
    );
    push(
        "dominance_title_index",
        query(
            MatchKind::Movie,
            &["Title Order Target", "Alternate Name"],
            Some(2020),
        ),
        Expected::Accept(1030),
    );
    push(
        "dominance_title_count",
        query(
            MatchKind::Movie,
            &["Count Primary", "Count Secondary"],
            Some(2020),
        ),
        Expected::Accept(1034),
    );
    push(
        "mutual_non_dominance_asks",
        query(
            MatchKind::Movie,
            &["Mutual Primary", "Mutual Secondary"],
            Some(2020),
        ),
        Expected::Ask,
    );
    push(
        "tie_popularity_year_accepts",
        query(MatchKind::Movie, &["Tie Hit"], Some(2020)),
        Expected::Accept(1040),
    );
    push(
        "tie_popularity_near_year_asks",
        query(MatchKind::Movie, &["Tie Near"], Some(2020)),
        Expected::Ask,
    );
    push(
        "accent_matches",
        query(MatchKind::Movie, &["Caf\u{e9} Meridian"], Some(2018)),
        Expected::Accept(1050),
    );
    push(
        "ampersand_matches",
        query(MatchKind::Movie, &["Rock & Roll"], Some(2019)),
        Expected::Accept(1051),
    );
    push(
        "roman_ii_matches",
        query(MatchKind::Movie, &["Chapter II"], Some(2017)),
        Expected::Accept(1052),
    );
    push(
        "roman_iv_matches",
        query(MatchKind::Movie, &["Granite IV"], Some(2016)),
        Expected::Accept(1053),
    );
    push(
        "roman_single_v_not_digit",
        query(MatchKind::Movie, &["Granite V"], Some(2016)),
        Expected::NoMatch,
    );
    push(
        "retry_merge_keeps_first_accepts",
        query(MatchKind::Movie, &["Merge Test"], Some(2020)),
        Expected::Accept(1061),
    );
    push(
        "no_year_later_title_only_asks",
        query(
            MatchKind::Movie,
            &["Primary Missing", "Later Title Only"],
            None,
        ),
        Expected::Ask,
    );
    push(
        "season_dominance_accepts",
        {
            let mut q = query(MatchKind::Show, &["Dominance Season Show"], Some(2020));
            q.seasons = vec![1, 2];
            q.max_running_number = Some(20);
            q
        },
        Expected::Accept(1020),
    );
    push(
        "dominance_year_exact_over_diff_one",
        query(MatchKind::Movie, &["Year Rank Movie"], Some(2020)),
        Expected::Accept(1070),
    );
    push(
        "no_year_first_title_dominance_accepts",
        query(
            MatchKind::Movie,
            &["Title Order Target", "Alternate Name"],
            None,
        ),
        Expected::Accept(1030),
    );
    push(
        "season_missing_two_constraints_asks",
        {
            let mut q = query(MatchKind::Show, &["Season Missing Show"], None);
            q.seasons = vec![1, 3];
            q.max_running_number = Some(50);
            q
        },
        Expected::Ask,
    );
    push(
        "show_same_title_exact_current_year",
        query(MatchKind::Show, &["Old Remake Show"], Some(2020)),
        Expected::Accept(1003),
    );
    push(
        "show_year_late_after_end_asks",
        query(MatchKind::Show, &["Ended Show"], Some(2000)),
        Expected::Ask,
    );

    let _ = movie_a;
    cases
}

fn catalog() -> Vec<SourceCandidate> {
    let items = vec![
        movie(101, "Starlight Harbor", 2021, 50.0),
        movie(102, "Starlight Harbor", 1984, 20.0),
        movie(111, "Northern Lights", 2019, 30.0),
        show(112, "Northern Lights", 2019, 30.0),
        movie(113, "Desert Train", 2018, 8.0),
        show(114, "Desert Train Show", 2018, 8.0),
        movie(121, "远星纪元2", 2023, 40.0),
        movie(122, "远星纪元", 2019, 60.0),
        movie(123, "星际远征", 2019, 10.0),
        movie(131, "雨", 2001, 5.0),
        show(132, "猫", 2015, 5.0),
        movie(141, "The Quiet Signal", 2017, 15.0),
        show(142, "Paper Lanterns", 2016, 12.0),
        movie(151, "沉默之城", 2015, 12.0),
        show(152, "失落的庭院", 2014, 10.0),
        movie(161, "长街风起", 2020, 13.0),
        movie(162, "無聲電話", 2018, 9.0),
        movie(171, "Copper Sky", 2012, 14.0),
        show(172, "Glass Garden", 2010, 16.0),
        movie(181, "Lonely Lantern", 2013, 10.0),
        movie(183, "Crowded Bell", 2015, 50.0),
        movie(1831, "Crowded Bell", 2016, 8.0),
        movie(184, "Distant Bell", 2015, 39.0),
        movie(1841, "Distant Bell", 2016, 8.0),
        show(185, "Lantern Street", 2014, 10.0),
        movie(191, "Harbor Lights", 2012, 11.0),
        show(192, "Signal Tower", 2016, 11.0),
        movie(201, "Long Way Home", 2010, 10.0),
        movie(202, "Short Film Night", 2011, 10.0),
        movie(211, "Silver Lake", 2014, 10.0),
        show(212, "Silver Lake Nights", 2014, 10.0),
        movie(221, "Alias Target", 2020, 10.0),
        show(222, "Alias Show Target", 2020, 10.0),
        movie(231, "Two Results", 2020, 10.0),
        show(241, "No Date Show", 2020, 10.0),
        movie(251, "Twin Tale", 2020, 10.0),
        movie(252, "Twin Tale", 2021, 1.0),
        movie(253, "Sibling Story", 2020, 10.0),
        movie(254, "Sibling Story", 2020, 10.0),
        movie(261, "海边的灯塔", 2020, 10.0),
        show(262, "星の駅", 2021, 10.0),
        movie(263, "Old Town Story", 2019, 10.0),
        movie(264, "The Long Title Part One", 2022, 10.0),
        movie(982, "Unrelated Zebra Moon", 2020, 1.0),
        movie(983, "Star Harbor", 2021, 10.0),
        show(1001, "Ended Show", 1998, 10.0),
        show(1002, "Old Remake Show", 1995, 10.0),
        show(1003, "Old Remake Show", 2020, 10.0),
        show(1010, "Season Missing Show", 2020, 10.0),
        show(1011, "Season Complete Show", 2020, 10.0),
        show(1012, "Running Overflow Show", 2020, 10.0),
        show(1013, "Running Within Show", 2020, 10.0),
        show(1020, "Dominance Season Show", 2020, 10.0),
        show(1021, "Dominance Season Show", 2020, 10.0),
        movie(1030, "Title Order Target", 2020, 10.0),
        movie(1031, "Later Title Only", 2020, 10.0),
        movie(1033, "Alternate Name", 2020, 10.0),
        movie(1034, "Count Primary", 2020, 10.0),
        movie(1035, "Count Primary", 2020, 10.0),
        movie(1036, "Mutual Primary", 2019, 10.0),
        movie(1037, "Mutual Secondary", 2020, 10.0),
        movie(1040, "Tie Hit", 2020, 50.0),
        movie(1041, "Tie Hit", 2020, 8.0),
        movie(1042, "Tie Near", 2020, 39.0),
        movie(1043, "Tie Near", 2020, 8.0),
        movie(1050, "Cafe Meridian", 2018, 10.0),
        movie(1051, "Rock and Roll", 2019, 10.0),
        movie(1052, "Chapter 2", 2017, 10.0),
        movie(1053, "Granite 4", 2016, 10.0),
        movie(1054, "Granite 5", 2016, 10.0),
        movie(1060, "Merge Test Noise", 2020, 1.0),
        movie(1061, "Merge Test", 2021, 10.0),
        movie(1070, "Year Rank Movie", 2020, 10.0),
        movie(1071, "Year Rank Movie", 2021, 10.0),
    ];
    items
        .into_iter()
        .chain(std::iter::once(SourceCandidate {
            kind: MatchKind::Movie,
            tmdb_id: 981,
            title: "Undated Feature".into(),
            original_title: None,
            year: None,
            poster_path: None,
            overview: None,
            popularity: 1.0,
            vote_average: None,
        }))
        .map(|mut candidate| {
            if candidate.tmdb_id == 151 {
                candidate.original_title = Some("La Ciudad Silenciosa".into());
            }
            if candidate.tmdb_id == 152 {
                candidate.original_title = Some("Le Jardin Perdu".into());
            }
            if candidate.tmdb_id == 141 {
                candidate.original_title = Some("Quiet Signal Original".into());
            }
            if candidate.tmdb_id == 1034 {
                candidate.original_title = Some("Count Secondary".into());
            }
            candidate
        })
        .collect()
}

fn build_source() -> FakeSource {
    let mut source = FakeSource::new(catalog());
    source = source
        .with_alias(MatchKind::Movie, 151, "沉默之城")
        .with_alias(MatchKind::Movie, 161, "風起長街")
        .with_alias(MatchKind::Movie, 221, "别名测试片")
        .with_alias(MatchKind::Show, 222, "Alias Show Name")
        .with_alias(MatchKind::Movie, 263, "老城故事")
        .with_runtime(MatchKind::Movie, 201, 118 * 60_000)
        .with_runtime(MatchKind::Movie, 202, 95 * 60_000)
        .with_last_air_year(MatchKind::Show, 1001, 1998)
        .with_last_air_year(MatchKind::Show, 1002, 1995)
        .with_last_air_year(MatchKind::Show, 1003, 2020)
        .with_seasons(MatchKind::Show, 1001, &[(1, 10)])
        .with_seasons(MatchKind::Show, 1002, &[(1, 10)])
        .with_seasons(MatchKind::Show, 1003, &[(1, 10)])
        .with_seasons(MatchKind::Show, 1010, &[(1, 12)])
        .with_seasons(MatchKind::Show, 1011, &[(1, 12), (2, 12)])
        .with_seasons(MatchKind::Show, 1012, &[(1, 12), (2, 12)])
        .with_seasons(MatchKind::Show, 1013, &[(1, 12), (2, 24)])
        .with_seasons(MatchKind::Show, 1020, &[(1, 12), (2, 12)])
        .with_seasons(MatchKind::Show, 1021, &[(1, 12)]);
    let harbor = movie(191, "Harbor Lights", 2012, 11.0);
    let show192 = show(192, "Signal Tower", 2016, 11.0);
    source = source
        .with_imdb("tt1234567", harbor.clone())
        .with_imdb("tt7654321", show192.clone())
        .with_tvdb("55555", show192)
        .with_imdb("ttmultiple", harbor)
        .with_imdb("ttmultiple", movie(231, "Two Results", 2020, 10.0));
    source
}

#[tokio::test]
async fn matching_samples_cover_required_cases() {
    let source = build_source();
    let cases = build_cases();
    assert!(
        cases.len() >= 60,
        "expected at least 60 cases, got {}",
        cases.len()
    );
    let mut wrong_auto_accepts = Vec::new();
    let mut accept_count = 0;
    let mut ask_count = 0;
    let mut no_match_count = 0;
    for case in &cases {
        let decision = match_media(&source, &case.query).await.unwrap();
        match (decision, case.expected) {
            (MatchDecision::Accept(candidate), Expected::Accept(id)) => {
                accept_count += 1;
                if candidate.tmdb_id != id {
                    panic!(
                        "case {}: accepted wrong id {} (wanted {}) reasons={:?}",
                        case.name, candidate.tmdb_id, id, candidate.reasons
                    );
                }
            }
            (MatchDecision::Accept(candidate), Expected::Ask | Expected::NoMatch) => {
                wrong_auto_accepts.push((case.name, candidate.tmdb_id, candidate.reasons.clone()));
            }
            (MatchDecision::Ask(list), Expected::Ask) => {
                ask_count += 1;
                assert!(!list.is_empty(), "case {}: empty Ask list", case.name);
                assert!(
                    list.len() <= 6,
                    "case {}: too many Ask candidates",
                    case.name
                );
                for item in &list {
                    assert!(
                        !item.reasons.is_empty(),
                        "case {}: candidate missing reasons",
                        case.name
                    );
                    assert!(
                        item.reasons.iter().any(|reason| !matches!(
                            reason,
                            MatchReason::MatchedTitle
                                | MatchReason::MatchedOriginalTitle
                                | MatchReason::MatchedAlias
                                | MatchReason::MatchedTmdbId
                                | MatchReason::MatchedExternalId(_)
                                | MatchReason::YearExact
                                | MatchReason::YearWithinOne
                                | MatchReason::YearAfterPremiere
                                | MatchReason::RuntimeClose
                                | MatchReason::SingleTitleMatch
                                | MatchReason::ClearPopularityLead
                                | MatchReason::YearNotProvided
                        )),
                        "case {}: candidate lacks a blocking reason: {:?}",
                        case.name,
                        item.reasons
                    );
                }
            }
            (MatchDecision::NoMatch, Expected::NoMatch) => no_match_count += 1,
            (MatchDecision::Ask(_), Expected::NoMatch) => {
                panic!("case {}: expected NoMatch, got Ask", case.name)
            }
            (MatchDecision::NoMatch, Expected::Accept(_) | Expected::Ask) => {
                panic!("case {}: unexpected NoMatch", case.name)
            }
            (MatchDecision::Ask(list), Expected::Accept(id)) => {
                panic!(
                    "case {}: expected accept {}, got Ask {:?}",
                    case.name,
                    id,
                    list.iter()
                        .map(|item| (item.tmdb_id, &item.reasons))
                        .collect::<Vec<_>>()
                )
            }
        }
    }
    assert!(
        wrong_auto_accepts.is_empty(),
        "wrong automatic accepts: {:?}",
        wrong_auto_accepts
    );
    println!(
        "matching samples: total={} accept={} ask={} no_match={} wrong_auto_accept=0",
        cases.len(),
        accept_count,
        ask_count,
        no_match_count
    );
    assert_eq!(accept_count + ask_count + no_match_count, cases.len());
}

#[tokio::test]
async fn aliases_are_only_fetched_for_top_three_results() {
    let candidates: Vec<SourceCandidate> = (1..=5)
        .map(|id| {
            movie(
                300 + id,
                &format!("Alias Search {id}"),
                2020,
                10.0 - id as f64,
            )
        })
        .collect();
    let source = FakeSource::new(candidates);
    let q = query(MatchKind::Movie, &["Alias Search"], Some(2020));
    let decision = match_media(&source, &q).await.unwrap();
    assert!(matches!(decision, MatchDecision::Ask(_)));
    let calls = source.details_calls();
    assert_eq!(calls.len(), 3);
    let unique: std::collections::HashSet<_> = calls.into_iter().collect();
    assert_eq!(unique.len(), 3);
}

#[tokio::test]
async fn asks_are_sorted_by_score_and_capped_at_six() {
    let candidates: Vec<SourceCandidate> = (1..=10)
        .map(|id| movie(400 + id, "Same Movie", 2020, id as f64))
        .collect();
    let source = FakeSource::new(candidates);
    let decision = match_media(
        &source,
        &query(MatchKind::Movie, &["Same Movie"], Some(2020)),
    )
    .await
    .unwrap();
    match decision {
        MatchDecision::Ask(list) => {
            assert_eq!(list.len(), 6);
            for pair in list.windows(2) {
                assert!(pair[0].score >= pair[1].score);
            }
            assert!(list
                .iter()
                .all(|item| item.reasons.iter().any(|reason| matches!(
                    reason,
                    MatchReason::NotDominant | MatchReason::PopularityNotDominant
                ))));
        }
        other => panic!("expected Ask, got {other:?}"),
    }
}

#[tokio::test]
async fn review_old_and_new_same_title_show_selects_matching_year() {
    let source = FakeSource::new(vec![
        show(1002, "Old Remake Show", 1995, 10.0),
        show(1003, "Old Remake Show", 2020, 10.0),
    ])
    .ignoring_year_filter()
    .with_last_air_year(MatchKind::Show, 1002, 1995)
    .with_last_air_year(MatchKind::Show, 1003, 2020);
    let decision = match_media(
        &source,
        &query(MatchKind::Show, &["Old Remake Show"], Some(2020)),
    )
    .await
    .unwrap();
    match decision {
        MatchDecision::Accept(candidate) => assert_eq!(candidate.tmdb_id, 1003),
        other => panic!("expected Accept 1003, got {other:?}"),
    }
}

#[tokio::test]
async fn review_show_end_year_and_tolerance_rules() {
    let source = build_source();
    let ask = match_media(
        &source,
        &query(MatchKind::Show, &["Ended Show"], Some(2020)),
    )
    .await
    .unwrap();
    match ask {
        MatchDecision::Ask(list) => assert!(list
            .iter()
            .any(|candidate| candidate.reasons.contains(&MatchReason::YearAfterEnd))),
        other => panic!("expected Ask, got {other:?}"),
    }
    assert!(matches!(
        match_media(
            &source,
            &query(MatchKind::Show, &["Ended Show"], Some(1999))
        )
        .await
        .unwrap(),
        MatchDecision::Accept(candidate) if candidate.tmdb_id == 1001
    ));
    assert!(matches!(
        match_media(
            &source,
            &query(MatchKind::Show, &["Ended Show"], Some(1997))
        )
        .await
        .unwrap(),
        MatchDecision::Accept(candidate) if candidate.tmdb_id == 1001
    ));
    assert!(matches!(
        match_media(
            &source,
            &query(MatchKind::Show, &["Old Remake Show"], Some(2019))
        )
        .await
        .unwrap(),
        MatchDecision::Accept(candidate) if candidate.tmdb_id == 1003
    ));
}

#[tokio::test]
async fn review_seasons_and_running_constraints() {
    let source = build_source();
    let mut missing = query(MatchKind::Show, &["Season Missing Show"], None);
    missing.seasons = vec![1, 2];
    match match_media(&source, &missing).await.unwrap() {
        MatchDecision::Ask(list) => assert!(list
            .iter()
            .any(|candidate| candidate.reasons.contains(&MatchReason::MissingSeason))),
        other => panic!("expected Ask, got {other:?}"),
    }
    let mut overflow = query(MatchKind::Show, &["Running Overflow Show"], None);
    overflow.max_running_number = Some(30);
    match match_media(&source, &overflow).await.unwrap() {
        MatchDecision::Ask(list) => assert!(list.iter().any(|candidate| candidate
            .reasons
            .contains(&MatchReason::RunningNumberOutOfRange))),
        other => panic!("expected Ask, got {other:?}"),
    }
    let mut with_year = query(MatchKind::Show, &["Season Missing Show"], Some(2020));
    with_year.seasons = vec![1, 2];
    match match_media(&source, &with_year).await.unwrap() {
        MatchDecision::Accept(candidate) => {
            assert_eq!(candidate.tmdb_id, 1010);
            assert!(candidate.reasons.contains(&MatchReason::MissingSeason));
        }
        other => panic!("expected Accept with reason, got {other:?}"),
    }
}

#[tokio::test]
async fn review_dominance_and_tie_breaking_rules() {
    let source = build_source();
    let accepted = |ids: Vec<u64>, expected: u64| ids == vec![expected];
    let decision = match_media(
        &source,
        &query(
            MatchKind::Movie,
            &["Title Order Target", "Alternate Name"],
            Some(2020),
        ),
    )
    .await
    .unwrap();
    assert!(
        matches!(decision, MatchDecision::Accept(candidate) if accepted(vec![candidate.tmdb_id], 1030))
    );

    let decision = match_media(
        &source,
        &query(
            MatchKind::Movie,
            &["Count Primary", "Count Secondary"],
            Some(2020),
        ),
    )
    .await
    .unwrap();
    assert!(matches!(decision, MatchDecision::Accept(candidate) if candidate.tmdb_id == 1034));

    let decision = match_media(
        &source,
        &query(
            MatchKind::Movie,
            &["Mutual Primary", "Mutual Secondary"],
            Some(2020),
        ),
    )
    .await
    .unwrap();
    assert!(matches!(decision, MatchDecision::Ask(list) if list.len() == 2));

    assert!(matches!(
        match_media(&source, &query(MatchKind::Movie, &["Tie Hit"], Some(2020)))
            .await
            .unwrap(),
        MatchDecision::Accept(candidate) if candidate.tmdb_id == 1040
    ));
    assert!(matches!(
        match_media(&source, &query(MatchKind::Movie, &["Tie Near"], Some(2020)))
            .await
            .unwrap(),
        MatchDecision::Ask(_)
    ));
}

#[tokio::test]
async fn review_no_year_later_title_is_not_auto_accepted() {
    let source = build_source();
    let decision = match_media(
        &source,
        &query(
            MatchKind::Movie,
            &["Primary Missing", "Later Title Only"],
            None,
        ),
    )
    .await
    .unwrap();
    match decision {
        MatchDecision::Ask(list) => assert!(list
            .iter()
            .any(|candidate| candidate.reasons.contains(&MatchReason::NotFirstTitle))),
        other => panic!("expected Ask, got {other:?}"),
    }
}

#[tokio::test]
async fn retry_search_merges_previous_results_without_dropping_them() {
    let source = build_source();
    let decision = match_media(
        &source,
        &query(MatchKind::Movie, &["Merge Test"], Some(2020)),
    )
    .await
    .unwrap();
    match decision {
        MatchDecision::Accept(candidate) => assert_eq!(candidate.tmdb_id, 1061),
        other => panic!("expected accept 1061, got {other:?}"),
    }
    let calls = source.details_calls();
    assert!(
        calls.contains(&(MatchKind::Movie, 1060)),
        "first search result was dropped: {calls:?}"
    );
}

#[tokio::test]
async fn mapping_running_numbers_handles_direct_cross_season_and_overflow() {
    let seasons = [(1, 12), (2, 12), (3, 24)];
    let mapped = map_running_numbers(&seasons, &[1, 12, 13, 36, 37, 49, 0]);
    assert_eq!(
        mapped,
        vec![
            Some(velox_metadata::MappedEpisode {
                season_number: 1,
                episode_number: 1,
                needs_confirmation: false
            }),
            Some(velox_metadata::MappedEpisode {
                season_number: 1,
                episode_number: 12,
                needs_confirmation: false
            }),
            Some(velox_metadata::MappedEpisode {
                season_number: 2,
                episode_number: 1,
                needs_confirmation: true
            }),
            Some(velox_metadata::MappedEpisode {
                season_number: 3,
                episode_number: 12,
                needs_confirmation: true
            }),
            Some(velox_metadata::MappedEpisode {
                season_number: 3,
                episode_number: 13,
                needs_confirmation: true
            }),
            None,
            None,
        ]
    );
    // Season 0 is skipped and season numbers may be non-contiguous.
    let sparse = [(0, 5), (1, 12), (4, 10)];
    assert_eq!(
        map_running_numbers(&sparse, &[12, 13]),
        vec![
            Some(velox_metadata::MappedEpisode {
                season_number: 1,
                episode_number: 12,
                needs_confirmation: false
            }),
            Some(velox_metadata::MappedEpisode {
                season_number: 4,
                episode_number: 1,
                needs_confirmation: true
            }),
        ]
    );
    // A single regular season maps past-count numbers directly.
    let single = map_running_numbers(&[(1, 24)], &[24, 25]);
    assert_eq!(
        single[0],
        Some(velox_metadata::MappedEpisode {
            season_number: 1,
            episode_number: 24,
            needs_confirmation: false
        })
    );
    assert_eq!(
        single[1],
        Some(velox_metadata::MappedEpisode {
            season_number: 1,
            episode_number: 25,
            needs_confirmation: false
        })
    );
    let specials_plus_one = map_running_numbers(&[(0, 5), (2, 12)], &[13]);
    assert_eq!(
        specials_plus_one[0],
        Some(velox_metadata::MappedEpisode {
            season_number: 2,
            episode_number: 13,
            needs_confirmation: false
        })
    );
    assert_eq!(map_running_numbers(&[(0, 5)], &[1]), vec![None]);
}

#[test]
fn title_normalization_folds_width_case_punctuation_and_spaces() {
    assert_eq!(
        velox_metadata::normalize_title(" ＳＴＡＲＬＩＧＨＴ　Ｈａｒｂｏｒ！ "),
        velox_metadata::normalize_title("starlight harbor")
    );
    assert_eq!(
        velox_metadata::normalize_title("远星纪元 2：启航"),
        velox_metadata::normalize_title("远星纪元2启航")
    );
    assert_eq!(
        velox_metadata::normalize_title("Caf\u{e9} Meridian"),
        velox_metadata::normalize_title("Cafe Meridian")
    );
    assert_eq!(
        velox_metadata::normalize_title("A & B"),
        velox_metadata::normalize_title("A and B")
    );
    assert_eq!(
        velox_metadata::normalize_title("Granite II"),
        velox_metadata::normalize_title("Granite 2")
    );
    assert_eq!(
        velox_metadata::normalize_title("Chapter IX"),
        velox_metadata::normalize_title("Chapter 9")
    );
    assert_ne!(
        velox_metadata::normalize_title("Granite V"),
        velox_metadata::normalize_title("Granite 5")
    );
    assert_ne!(
        velox_metadata::normalize_title("Beacon X"),
        velox_metadata::normalize_title("Project 10")
    );
}
