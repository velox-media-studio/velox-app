//! The readings of characters that have several.
//!
//! Search matches every reading listed here. Sorting and the A-Z index need
//! one, and guess it. These tables were put together
//! by hand for this project from everyday usage; they are not a dictionary.

use crate::variants::simplified;
use std::collections::HashMap;
use std::sync::LazyLock;

/// Common characters with several readings, the most likely one in a title
/// first. Characters that are not listed have one reading, the dictionary's
/// default: it also knows many literary readings nobody types, which would
/// crowd out the everyday ones.
#[rustfmt::skip]
const POLYPHONES: &[(char, &[&str])] = &[
    ('长', &["chang", "zhang"]),
    ('重', &["chong", "zhong"]),
    ('行', &["xing", "hang"]),
    ('乐', &["le", "yue"]),
    ('曾', &["ceng", "zeng"]),
    ('朝', &["chao", "zhao"]),
    ('传', &["chuan", "zhuan"]),
    ('弹', &["tan", "dan"]),
    ('调', &["diao", "tiao"]),
    ('藏', &["cang", "zang"]),
    ('都', &["dou", "du"]),
    ('还', &["hai", "huan"]),
    ('血', &["xue", "xie"]),
    ('着', &["zhe", "zhao", "zhuo"]),
    ('没', &["mei", "mo"]),
    ('单', &["dan", "shan", "chan"]),
    ('仇', &["chou", "qiu"]),
    ('盛', &["sheng", "cheng"]),
    ('了', &["le", "liao"]),
    ('得', &["de", "dei"]),
    ('地', &["di", "de"]),
    ('的', &["de", "di"]),
    ('和', &["he", "huo", "hu"]),
    ('大', &["da", "dai"]),
    ('便', &["bian", "pian"]),
    ('差', &["cha", "chai", "ci"]),
    ('参', &["can", "shen"]),
    ('强', &["qiang", "jiang"]),
    ('降', &["jiang", "xiang"]),
    ('觉', &["jue", "jiao"]),
    ('校', &["xiao", "jiao"]),
    ('角', &["jiao", "jue"]),
    ('率', &["shuai", "lv"]),
    ('给', &["gei", "ji"]),
    ('说', &["shuo", "shui"]),
    ('色', &["se", "shai"]),
    ('车', &["che", "ju"]),
    ('会', &["hui", "kuai"]),
    ('系', &["xi", "ji"]),
    ('阿', &["a", "e"]),
    ('那', &["na", "nei"]),
    ('哪', &["na", "nei"]),
    ('这', &["zhe", "zhei"]),
    ('谁', &["shui", "shei"]),
    ('什', &["shen", "shi"]),
    ('么', &["me", "mo", "yao"]),
    ('熟', &["shu", "shou"]),
    ('露', &["lu", "lou"]),
    ('壳', &["ke", "qiao"]),
    ('削', &["xiao", "xue"]),
    ('薄', &["bo", "bao"]),
    ('落', &["luo", "la", "lao"]),
    ('模', &["mo", "mu"]),
    ('秘', &["mi", "bi"]),
    ('泊', &["bo", "po"]),
    ('堡', &["bao", "bu", "pu"]),
    ('暴', &["bao", "pu"]),
    ('奇', &["qi", "ji"]),
    ('期', &["qi", "ji"]),
    ('区', &["qu", "ou"]),
    ('解', &["jie", "xie"]),
    ('查', &["cha", "zha"]),
    ('折', &["zhe", "she"]),
    ('扎', &["zha", "za"]),
    ('宿', &["su", "xiu"]),
    ('省', &["sheng", "xing"]),
    ('石', &["shi", "dan"]),
    ('识', &["shi", "zhi"]),
    ('似', &["si", "shi"]),
    ('属', &["shu", "zhu"]),
    ('术', &["shu", "zhu"]),
    ('提', &["ti", "di"]),
    ('吓', &["xia", "he"]),
    ('巷', &["xiang", "hang"]),
    ('番', &["fan", "pan"]),
    ('龟', &["gui", "jun"]),
    ('合', &["he", "ge"]),
    ('夹', &["jia", "ga"]),
    ('见', &["jian", "xian"]),
    ('茄', &["qie", "jia"]),
    ('劲', &["jin", "jing"]),
    ('颈', &["jing", "geng"]),
    ('卡', &["ka", "qia"]),
    ('括', &["kuo", "gua"]),
    ('俩', &["lia", "liang"]),
    ('绿', &["lv", "lu"]),
    ('脉', &["mai", "mo"]),
    ('埋', &["mai", "man"]),
    ('蔓', &["man", "wan"]),
    ('弄', &["nong", "long"]),
    ('胖', &["pang", "pan"]),
    ('朴', &["pu", "piao", "po"]),
    ('铅', &["qian", "yan"]),
    ('亲', &["qin", "qing"]),
    ('塞', &["sai", "se"]),
    ('厦', &["sha", "xia"]),
    ('食', &["shi", "si"]),
    ('刹', &["cha", "sha"]),
    ('伯', &["bo", "bai"]),
    ('柏', &["bai", "bo"]),
    ('臭', &["chou", "xiu"]),
    ('畜', &["chu", "xu"]),
    ('读', &["du", "dou"]),
    ('度', &["du", "duo"]),
    ('恶', &["e", "wu"]),
    ('否', &["fou", "pi"]),
    ('佛', &["fo", "fu"]),
    ('革', &["ge", "ji"]),
    ('虾', &["xia", "ha"]),
    ('蛤', &["ge", "ha"]),
    ('咖', &["ka", "ga"]),
    ('盖', &["gai", "ge"]),
    ('扛', &["kang", "gang"]),
    ('勒', &["le", "lei"]),
    ('六', &["liu", "lu"]),
    ('络', &["luo", "lao"]),
    ('抹', &["mo", "ma"]),
    ('南', &["nan", "na"]),
    ('娜', &["na", "nuo"]),
    ('迫', &["po", "pai"]),
    ('瀑', &["pu", "bao"]),
    ('栖', &["qi", "xi"]),
    ('圈', &["quan", "juan"]),
    ('若', &["ruo", "re"]),
    ('莎', &["sha", "suo"]),
    ('召', &["zhao", "shao"]),
    ('拾', &["shi", "she"]),
    ('叶', &["ye", "xie"]),
    ('员', &["yuan", "yun"]),
    ('轧', &["ya", "zha"]),
    ('殷', &["yin", "yan"]),
    ('尉', &["wei", "yu"]),
    ('蔚', &["wei", "yu"]),
    ('邪', &["xie", "ye"]),
    ('种', &["zhong", "chong"]),
    ('爪', &["zhua", "zhao"]),
    ('卜', &["bu", "bo"]),
    ('臂', &["bi", "bei"]),
    ('辟', &["pi", "bi"]),
    ('扁', &["bian", "pian"]),
    ('剥', &["bo", "bao"]),
    ('翟', &["di", "zhai"]),
    ('万', &["wan", "mo"]),
    ('尾', &["wei", "yi"]),
    ('仔', &["zi", "zai"]),
    ('禅', &["chan", "shan"]),
    ('裳', &["chang", "shang"]),
    ('拓', &["tuo", "ta"]),
    ('券', &["quan", "xuan"]),
    ('雀', &["que", "qiao"]),
    ('核', &["he", "hu"]),
    ('沈', &["shen", "chen"]),
    ('颤', &["chan", "zhan"]),
    ('磅', &["bang", "pang"]),
    ('绰', &["chuo", "chao"]),
    ('纤', &["xian", "qian"]),
    ('烙', &["lao", "luo"]),
    ('隽', &["jun", "juan"]),
    ('称', &["cheng", "chen"]),
    ('屏', &["ping", "bing"]),
    ('嚼', &["jiao", "jue"]),
    ('择', &["ze", "zhai"]),
    ('莞', &["wan", "guan"]),
    ('钥', &["yao", "yue"]),
    ('匙', &["shi", "chi"]),
    ('冯', &["feng", "ping"]),
    ('咳', &["ke", "hai"]),
    ('豁', &["huo", "hua"]),
    ('曝', &["bao", "pu"]),
    // Traditional characters that search folds into one above but that read
    // differently.
    ('著', &["zhu", "zhe"]),
    ('瞭', &["liao"]),
    ('幺', &["yao"]),
    ('縴', &["qian"]),
];

static TABLE: LazyLock<HashMap<char, &[&str]>> =
    LazyLock::new(|| POLYPHONES.iter().copied().collect());

/// [`WORDS`] by their first character.
static WORDS_BY_FIRST: LazyLock<HashMap<char, Vec<(&str, &str)>>> = LazyLock::new(|| {
    let mut by_first: HashMap<char, Vec<_>> = HashMap::new();
    for &(word, spelled) in WORDS {
        if let Some(first) = word.chars().next() {
            by_first.entry(first).or_default().push((word, spelled));
        }
    }
    by_first
});

/// Words that fix the reading, one syllable per character.
const WORDS: &[(&str, &str)] = &[
    ("调音", "tiao yin"),
    ("调酒", "tiao jiu"),
    ("调解", "tiao jie"),
    ("调教", "tiao jiao"),
    ("调味", "tiao wei"),
    ("调情", "tiao qing"),
    ("乐团", "yue tuan"),
    ("乐师", "yue shi"),
    ("乐手", "yue shou"),
    ("乐谱", "yue pu"),
    ("乐坛", "yue tan"),
    ("声乐", "sheng yue"),
    ("民乐", "min yue"),
    ("弦乐", "xian yue"),
    ("交响乐", "jiao xiang yue"),
    ("摇滚乐", "yao gun yue"),
    ("成都", "cheng du"),
    ("京都", "jing du"),
    ("帝都", "di du"),
    ("都城", "du cheng"),
    ("故都", "gu du"),
    ("大都会", "da du hui"),
    ("还原", "huan yuan"),
    ("还债", "huan zhai"),
    ("还愿", "huan yuan"),
    ("还击", "huan ji"),
    ("返还", "fan huan"),
    ("藏族", "zang zu"),
    ("藏地", "zang di"),
    ("地藏", "di zang"),
    ("弹药", "dan yao"),
    ("弹头", "dan tou"),
    ("核弹", "he dan"),
    ("炮弹", "pao dan"),
    ("飞弹", "fei dan"),
    ("弹幕", "dan mu"),
    ("朝霞", "zhao xia"),
    ("朝露", "zhao lu"),
    ("朝朝暮暮", "zhao zhao mu mu"),
    ("降魔", "xiang mo"),
    ("降龙", "xiang long"),
    ("降妖", "xiang yao"),
    ("降伏", "xiang fu"),
    ("投降", "tou xiang"),
    ("睡觉", "shui jiao"),
    ("午觉", "wu jiao"),
    ("主角", "zhu jue"),
    ("配角", "pei jue"),
    ("角色", "jue se"),
    ("角斗", "jue dou"),
    ("效率", "xiao lv"),
    ("概率", "gai lv"),
    ("频率", "pin lv"),
    ("成长", "cheng zhang"),
    ("生长", "sheng zhang"),
    ("增长", "zeng zhang"),
    ("长大", "zhang da"),
    ("长辈", "zhang bei"),
    ("长老", "zhang lao"),
    ("长官", "zhang guan"),
    ("长子", "zhang zi"),
    ("校长", "xiao zhang"),
    ("队长", "dui zhang"),
    ("班长", "ban zhang"),
    ("船长", "chuan zhang"),
    ("市长", "shi zhang"),
    ("部长", "bu zhang"),
    ("家长", "jia zhang"),
    ("首长", "shou zhang"),
    ("体重", "ti zhong"),
    ("沉重", "chen zhong"),
    ("重量", "zhong liang"),
    ("严重", "yan zhong"),
    ("贵重", "gui zhong"),
    ("尊重", "zun zhong"),
    ("重要", "zhong yao"),
    ("重大", "zhong da"),
    ("重点", "zhong dian"),
    ("银行", "yin hang"),
    ("行业", "hang ye"),
    ("行长", "hang zhang"),
    ("音乐", "yin yue"),
    ("乐器", "yue qi"),
    ("乐队", "yue dui"),
    ("乐章", "yue zhang"),
    ("乐曲", "yue qu"),
    ("朝阳", "zhao yang"),
    ("今朝", "jin zhao"),
    ("朝夕", "zhao xi"),
    ("自传", "zi zhuan"),
    ("传记", "zhuan ji"),
    ("外传", "wai zhuan"),
    ("列传", "lie zhuan"),
    // Words ending in 传 that are not biographies.
    ("宣传", "xuan chuan"),
    ("流传", "liu chuan"),
    ("遗传", "yi chuan"),
    ("导弹", "dao dan"),
    ("子弹", "zi dan"),
    ("炸弹", "zha dan"),
    ("调整", "tiao zheng"),
    ("空调", "kong tiao"),
    ("协调", "xie tiao"),
    ("调皮", "tiao pi"),
    ("西藏", "xi zang"),
    ("宝藏", "bao zang"),
    ("首都", "shou du"),
    ("著名", "zhu ming"),
    ("著作", "zhu zuo"),
    ("都市", "du shi"),
    ("古都", "gu du"),
    ("归还", "gui huan"),
    ("还乡", "huan xiang"),
    ("还魂", "huan hun"),
    ("生还", "sheng huan"),
    ("偿还", "chang huan"),
    ("着迷", "zhao mi"),
    ("睡着", "shui zhao"),
    ("着陆", "zhuo lu"),
    ("沉没", "chen mo"),
    ("淹没", "yan mo"),
    ("出没", "chu mo"),
    ("埋没", "mai mo"),
];

/// The everyday readings of `ch`, the most likely first; empty when it is not
/// listed.
pub(crate) fn readings_of(ch: char) -> &'static [&'static str] {
    // Most of a file name is ASCII, which has no readings.
    if ch.is_ascii() {
        return &[];
    }
    TABLE
        .get(&ch)
        .or_else(|| TABLE.get(&simplified(ch)))
        .copied()
        .unwrap_or(&[])
}

/// The reading to use at each position of `text`; `None` leaves the
/// character's default.
pub(crate) fn preferred(text: &[char]) -> Vec<Option<&'static str>> {
    let mut readings = vec![None; text.len()];
    if text.iter().all(char::is_ascii) {
        return readings;
    }
    let folded: Vec<char> = text.iter().map(|ch| simplified(*ch)).collect();
    for (at, ch) in text.iter().enumerate() {
        if ch.is_ascii() {
            continue;
        }
        let listed = TABLE.get(ch).or_else(|| TABLE.get(&folded[at]));
        if let Some(likely) = listed.and_then(|all| all.first()) {
            readings[at] = Some(*likely);
        }
    }
    // A title ending in 传 is a biography.
    for (at, ch) in folded.iter().enumerate() {
        if *ch == '传' && at > 0 && !folded.get(at + 1).is_some_and(|next| next.is_alphabetic()) {
            readings[at] = Some("zhuan");
        }
    }
    for (at, ch) in folded.iter().enumerate() {
        let Some(words) = WORDS_BY_FIRST.get(ch) else {
            continue;
        };
        for (word, spelled) in words {
            let mut rest = folded[at..].iter();
            if word.chars().all(|expected| rest.next() == Some(&expected)) {
                for (slot, syllable) in readings[at..].iter_mut().zip(spelled.split(' ')) {
                    *slot = Some(syllable);
                }
            }
        }
    }
    readings
}
