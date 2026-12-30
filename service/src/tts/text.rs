//! Text cleanup, truncation and deterministic segmentation for speech.
//!
//! This is an exact port of `tts/tts_service/text.py`: Markdown/code/URL
//! removal, whitespace normalization, sentence/word-aware truncation and the
//! 30/55-character spoken segmentation rules stay identical so personal assistant
//! devices read the same text as before.

use std::sync::LazyLock;

use regex::Regex;

use crate::config;

/// Long-text summary strategy. `Truncate` preserves the legacy behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryStrategy {
    Truncate,
    HeadTail,
    FirstKey,
    Items,
    Auto,
}

impl SummaryStrategy {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "truncate" | "default" => Some(Self::Truncate),
            "head_tail" | "headtail" => Some(Self::HeadTail),
            "first_key" | "firstkey" | "key" => Some(Self::FirstKey),
            "items" | "list" => Some(Self::Items),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Truncate => "truncate",
            Self::HeadTail => "head_tail",
            Self::FirstKey => "first_key",
            Self::Items => "items",
            Self::Auto => "auto",
        }
    }
}

const TRIM_CHARS: &str = " \t\r\n\x0C\x0B";
const SENTENCE_PUNCT: &str = "。！？!?；;….";
const END_PUNCT: &[&str] = &[
    "。", "！", "？", "!", "?", "；", ";", "…", ".", ",", "，", ":", "：",
];
const URL_BODY: &str = r"[A-Za-z0-9_\-\.~:/?#@!$&'()*+,;=]+";

static FENCED_BLOCK_WITH_LANG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)```[^\n]*\n.*?```").expect("fenced block regex"));
static FENCED_BLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)```.*?```").expect("fenced block regex"));
static MD_IMAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"!\[([^\]]*)\]\([^)]*\)").expect("image regex"));
static MD_LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[([^\]]*)\]\([^)]*\)").expect("link regex"));
static URL_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        format!(r"https?://{URL_BODY}"),
        format!(r"ftp://{URL_BODY}"),
        format!(r"www\.{URL_BODY}"),
    ]
    .into_iter()
    .map(|pattern| Regex::new(&pattern).expect("url regex"))
    .collect()
});
static LINE_QUOTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[ \t\f\v]*>[ \t\f\v]*").expect("quote regex"));
static LINE_HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[ \t\f\v]*#+[ \t\f\v]*").expect("heading regex"));
static LINE_BULLET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[ \t\f\v]*[-*+][ \t\f\v]+").expect("bullet regex"));
static LINE_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[ \t\f\v]*\d+[.)][ \t\f\v]+").expect("number regex"));
static LINE_SEPARATOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[ \t\f\v]*[-*_]+[ \t\f\v]*$").expect("separator regex"));
static TABLE_SEPARATOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[ \t\f\v|:\-]+$").expect("table separator regex"));
static WHITESPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[ \t\r\n\f\v]+").expect("whitespace regex"));

fn is_trim_char(ch: char) -> bool {
    TRIM_CHARS.contains(ch)
}

fn trim(value: &str) -> &str {
    value.trim_matches(is_trim_char)
}

fn is_sentence_punct(ch: char) -> bool {
    SENTENCE_PUNCT.contains(ch)
}

fn is_clause_punct(ch: char) -> bool {
    "，,、：:".contains(ch)
}

fn is_segment_closer(ch: char) -> bool {
    "”’）】」』)]}\"'".contains(ch)
}

/// Strip Markdown, code fences, links and bare URLs, keeping spoken prose.
/// Whitespace is collapsed to single spaces.
fn strip_markdown_blocks(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut current = FENCED_BLOCK_WITH_LANG
        .replace_all(&normalized, " ")
        .into_owned();
    current = FENCED_BLOCK.replace_all(&current, " ").into_owned();
    current = MD_IMAGE.replace_all(&current, "$1").into_owned();
    current = MD_LINK.replace_all(&current, "$1").into_owned();
    for pattern in URL_PATTERNS.iter() {
        current = pattern.replace_all(&current, " ").into_owned();
    }
    current
}

fn clean_one_line(line: &str) -> String {
    let mut line = line.to_string();
    for pattern in [&*LINE_QUOTE, &*LINE_HEADING, &*LINE_BULLET, &*LINE_NUMBER] {
        line = pattern.replace(&line, "").into_owned();
    }
    line = line.replace('|', " ");
    line = line.replace("**", "").replace("__", "").replace("~~", "");
    line = line.replace(['`', '*'], "");
    trim(&line).to_string()
}

fn clean_lines(text: &str) -> Vec<String> {
    let current = strip_markdown_blocks(text);
    let mut parts: Vec<String> = Vec::new();
    for line in current.split('\n') {
        let separator =
            LINE_SEPARATOR.is_match(line) || (line.contains('|') && TABLE_SEPARATOR.is_match(line));
        if separator {
            continue;
        }
        let cleaned = clean_one_line(line);
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
    }
    parts
}

pub fn clean_text(text: &str) -> String {
    let joined = clean_lines(text).join(" ");
    let replaced: String = joined
        .chars()
        .map(|ch| {
            let code = ch as u32;
            if code < 32 || code == 127 { ' ' } else { ch }
        })
        .collect();
    let collapsed = WHITESPACE.replace_all(&replaced, " ");
    trim(&collapsed).to_string()
}

/// Clip to at most `limit` characters, preferring a sentence/word cut. Mirrors
/// Python's `truncate_chars` (including the 40% minimum keep rule).
pub fn truncate_chars(text: &str, limit: usize) -> String {
    if limit < 1 || text.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= limit {
        return trim(text).to_string();
    }

    let mut total = 0usize;
    let mut end = 0usize;
    let mut last_sentence_end: Option<usize> = None;
    let mut last_sentence_chars = 0usize;
    let mut last_space_end: Option<usize> = None;
    let mut last_space_chars = 0usize;
    for (index, &ch) in chars.iter().enumerate() {
        if total >= limit {
            break;
        }
        total += 1;
        end = index + 1;
        if is_sentence_punct(ch) {
            last_sentence_end = Some(end);
            last_sentence_chars = total;
        } else if matches!(ch, ' ' | '\t' | '\n') {
            last_space_end = Some(end);
            last_space_chars = total;
        }
    }

    let min_keep = ((limit * 2) / 5).max(1);
    let slice =
        |upto: usize| -> String { trim(&chars[..upto].iter().collect::<String>()).to_string() };
    if let Some(sentence_end) = last_sentence_end
        && last_sentence_chars >= min_keep
    {
        return slice(sentence_end);
    }
    if let Some(space_end) = last_space_end
        && last_space_chars >= min_keep
    {
        return slice(space_end);
    }
    slice(end)
}

pub fn ends_with_punctuation(value: &str) -> bool {
    END_PUNCT.iter().any(|mark| value.ends_with(mark))
}

fn split_sentences(text: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        current.push(ch);
        if is_sentence_punct(ch) || matches!(ch, ';' | '\n') {
            let piece = trim(&current).to_string();
            if !piece.is_empty() {
                sentences.push(piece);
            }
            current.clear();
        }
    }
    let tail = trim(&current).to_string();
    if !tail.is_empty() {
        sentences.push(tail);
    }
    sentences
}

fn append_sentence(target: &mut String, sentence: &str) {
    if sentence.is_empty() {
        return;
    }
    if !target.is_empty() && sentence.chars().next().is_some_and(|ch| ch.is_ascii()) {
        target.push(' ');
    }
    target.push_str(sentence);
}

/// Extract list-like raw lines (bullets, numbers, table rows, headings) after
/// Markdown cleanup. Returns `(is_item, cleaned_text)` pairs.
fn raw_item_lines(text: &str) -> Vec<String> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut fenced = false;
    let mut candidate_lines: Vec<String> = Vec::new();
    let mut item_count = 0usize;
    for raw in normalized.split('\n') {
        let line = raw.trim();
        if line.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced || line.is_empty() {
            continue;
        }
        if LINE_SEPARATOR.is_match(line) || (line.contains('|') && TABLE_SEPARATOR.is_match(line)) {
            continue;
        }
        let itemish = LINE_BULLET.is_match(line)
            || LINE_NUMBER.is_match(line)
            || line.starts_with('#')
            || line.contains('|')
            || line.starts_with('>');
        if itemish {
            item_count += 1;
        }
        candidate_lines.push(line.to_string());
    }
    if item_count < 2 {
        return Vec::new();
    }
    candidate_lines
        .into_iter()
        .map(|line| {
            let cleaned = strip_markdown_blocks(&line);
            clean_one_line(&cleaned)
        })
        .filter(|line| !line.is_empty())
        .collect()
}

fn summarize_items(text: &str, max_chars: usize) -> Option<String> {
    let items = raw_item_lines(text);
    if items.len() < 2 {
        return None;
    }
    let separator = "\u{ff1b}";
    let per_item = (max_chars / 3).clamp(16, 64);
    let mut joined = String::new();
    for item in items {
        let piece = truncate_chars(&item, per_item);
        if piece.is_empty() {
            continue;
        }
        let extra = piece.chars().count() + if joined.is_empty() { 0 } else { 1 };
        if joined.chars().count() + extra > max_chars {
            if joined.is_empty() {
                return Some(truncate_chars(&piece, max_chars));
            }
            break;
        }
        if !joined.is_empty() {
            joined.push_str(separator);
        }
        joined.push_str(&piece);
    }
    (!joined.is_empty()).then_some(joined)
}

fn summarize_head_tail(body: &str, max_chars: usize) -> String {
    if body.chars().count() <= max_chars {
        return body.to_string();
    }
    let marker = "\u{2026}\u{2026}";
    let marker_len = 2usize;
    if max_chars <= marker_len + 2 {
        return truncate_chars(body, max_chars);
    }
    let available = max_chars - marker_len;
    let head_budget = ((available * 3) / 5).max(1);
    let tail_budget = available.saturating_sub(head_budget).max(1);
    let head = truncate_chars(body, head_budget);
    let chars: Vec<char> = body.chars().collect();
    let tail_start = chars.len().saturating_sub(tail_budget);
    let tail: String = chars[tail_start..].iter().collect();
    let tail = trim(&tail);
    let total_budget = max_chars.saturating_sub(head.chars().count() + marker_len);
    let tail = truncate_from_end(tail, total_budget);
    format!("{head}{marker}{tail}")
}

fn truncate_from_end(text: &str, limit: usize) -> String {
    if limit == 0 || text.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= limit {
        return trim(text).to_string();
    }
    trim(&chars[chars.len() - limit..].iter().collect::<String>()).to_string()
}

fn keyword_score(sentence: &str) -> usize {
    // Keywords encoded as escapes to keep source ASCII-safe.
    const KEYWORDS: &[&str] = &[
        "\u{7ed3}\u{8bba}",
        "\u{603b}\u{7ed3}",
        "\u{91cd}\u{70b9}",
        "\u{5173}\u{952e}",
        "\u{6ce8}\u{610f}",
        "\u{52a1}\u{5fc5}",
        "\u{56e0}\u{6b64}",
        "\u{5efa}\u{8bae}",
        "\u{63d0}\u{9192}",
        "\u{6700}\u{65b0}",
        "\u{901a}\u{77e5}",
        "\u{7d27}\u{6025}",
        "\u{622a}\u{6b62}",
        "\u{91d1}\u{989d}",
        "\u{65f6}\u{95f4}",
        "\u{7ed3}\u{679c}",
        "\u{65b9}\u{6848}",
        "\u{51b3}\u{5b9a}",
        "\u{5f71}\u{54cd}",
        "\u{98ce}\u{9669}",
        "import",
        "error",
        "warning",
        "result",
        "summary",
        "important",
        "deadline",
    ];
    let lower = sentence.to_ascii_lowercase();
    let mut score = 0usize;
    for keyword in KEYWORDS {
        if lower.contains(keyword) {
            score += 3;
        }
    }
    score += sentence
        .chars()
        .filter(|ch| ch.is_ascii_digit())
        .count()
        .min(6);
    if sentence.contains('%') || sentence.contains('\u{ff05}') {
        score += 2;
    }
    score
}

fn summarize_first_key(body: &str, max_chars: usize) -> String {
    if body.chars().count() <= max_chars {
        return body.to_string();
    }
    let sentences = split_sentences(body);
    if sentences.len() <= 1 {
        return truncate_chars(body, max_chars);
    }
    let first = truncate_chars(&sentences[0], (max_chars * 45 / 100).max(8));
    let mut selected: Vec<(usize, String)> = vec![(0, first)];
    let mut used = selected[0].1.chars().count();

    // Try to include the second sentence as part of "first sentences".
    let second = truncate_chars(
        &sentences[1],
        max_chars.saturating_sub(used).min(max_chars / 3),
    );
    if !second.is_empty() && used + second.chars().count() <= max_chars {
        used += second.chars().count();
        selected.push((1, second));
    }

    let mut candidates: Vec<(usize, usize, String)> = Vec::new();
    for (index, sentence) in sentences.iter().enumerate().skip(2) {
        let base = keyword_score(sentence);
        let position_bonus = sentence_position_bonus(index);
        let score = base * 10 + position_bonus;
        if base > 0 || index < 4 {
            candidates.push((index, score, sentence.clone()));
        }
    }
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (index, _, sentence) in candidates {
        if selected.iter().any(|(existing, _)| *existing == index) {
            continue;
        }
        let remaining = max_chars.saturating_sub(used);
        if remaining < 8 {
            break;
        }
        let piece = truncate_chars(&sentence, remaining);
        if piece.is_empty() {
            continue;
        }
        // Skip near-duplicates of already selected text.
        let normalized: String = piece
            .chars()
            .filter(|ch| !ch.is_whitespace() && !is_sentence_punct(*ch))
            .collect();
        if normalized.is_empty()
            || selected.iter().any(|(_, existing)| {
                existing
                    .chars()
                    .filter(|ch| !ch.is_whitespace() && !is_sentence_punct(*ch))
                    .collect::<String>()
                    == normalized
            })
        {
            continue;
        }
        used += piece.chars().count();
        selected.push((index, piece));
    }
    selected.sort_by_key(|(index, _)| *index);
    let mut output = String::new();
    for (_, sentence) in selected {
        append_sentence(&mut output, &sentence);
    }
    truncate_chars(&output, max_chars)
}

fn sentence_position_bonus(index: usize) -> usize {
    match index {
        0 => 6,
        1 => 5,
        2 => 4,
        3 => 3,
        _ => 1,
    }
}

/// Summarize the cleaned/raw body according to `strategy`.
fn summarize_body(
    raw_text: &str,
    body: &str,
    max_chars: usize,
    strategy: SummaryStrategy,
) -> String {
    match strategy {
        SummaryStrategy::Truncate => truncate_chars(body, max_chars),
        SummaryStrategy::HeadTail => summarize_head_tail(body, max_chars),
        SummaryStrategy::FirstKey => summarize_first_key(body, max_chars),
        SummaryStrategy::Items => summarize_items(raw_text, max_chars)
            .unwrap_or_else(|| summarize_first_key(body, max_chars)),
        SummaryStrategy::Auto => summarize_items(raw_text, max_chars)
            .unwrap_or_else(|| summarize_first_key(body, max_chars)),
    }
}

/// Compose the text sent to TTS: optional label first, then the cleaned body.
/// Uses the legacy truncation strategy.
pub fn build_spoken_text(text: &str, label: Option<&str>, max_chars: u32) -> String {
    build_spoken_text_with(text, label, max_chars, SummaryStrategy::Truncate)
}

/// Compose the text sent to TTS with an explicit summary strategy.
pub fn build_spoken_text_with(
    text: &str,
    label: Option<&str>,
    max_chars: u32,
    strategy: SummaryStrategy,
) -> String {
    let body = clean_text(text);
    if body.is_empty() {
        return String::new();
    }
    let body = summarize_body(text, &body, max_chars as usize, strategy);
    let label_text = label.unwrap_or("");
    let mut prefix = clean_text(label_text);
    if prefix.is_empty() {
        return body;
    }
    prefix = truncate_chars(&prefix, config::LABEL_MAX_CHARS);
    if !ends_with_punctuation(&prefix) {
        prefix.push('。');
    }
    format!("{prefix}{body}")
}

fn segment_cut(chars: &[char], start: usize, limit: usize) -> usize {
    let length = chars.len();
    let hard_end = (start + limit).min(length);
    if hard_end >= length {
        return length;
    }
    let lower = hard_end.min(start + (limit / 2).max(1));
    for predicate in [
        is_sentence_punct as fn(char) -> bool,
        is_clause_punct as fn(char) -> bool,
    ] {
        let mut found: Option<usize> = None;
        for index in lower..hard_end {
            if predicate(chars[index]) {
                let mut cut = index + 1;
                while cut < hard_end && is_segment_closer(chars[cut]) {
                    cut += 1;
                }
                found = Some(cut);
            }
        }
        if let Some(cut) = found {
            return cut;
        }
    }
    if hard_end > lower {
        for index in (lower..hard_end).rev() {
            if chars[index].is_whitespace() && index > start {
                return index;
            }
        }
    }
    hard_end
}

/// Split cleaned spoken text into ordered chunks without dropping words.
pub fn split_spoken_segments(text: &str) -> Vec<String> {
    let normalized = trim(text);
    if normalized.is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = normalized.chars().collect();
    let length = chars.len();
    let mut segments: Vec<String> = Vec::new();
    let mut position = 0usize;
    while position < length {
        while position < length && is_trim_char(chars[position]) {
            position += 1;
        }
        if position >= length {
            break;
        }
        let limit = if segments.is_empty() {
            config::RuntimeSettings::defaults_from_env().first_segment_chars as usize
        } else {
            config::RuntimeSettings::defaults_from_env().segment_chars as usize
        };
        let mut cut = segment_cut(&chars, position, limit);
        if cut <= position {
            cut = length.min(position + 1);
        }
        let piece: String = chars[position..cut].iter().collect();
        let piece = trim(&piece).to_string();
        if !piece.is_empty() {
            segments.push(piece);
        }
        position = cut;
    }
    segments
}

/// Segmentation with explicit limits (used by the live service where the
/// admin page can tune segment sizes at runtime).
pub fn split_spoken_segments_with(
    text: &str,
    first_segment_chars: usize,
    segment_chars: usize,
) -> Vec<String> {
    let normalized = trim(text);
    if normalized.is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = normalized.chars().collect();
    let length = chars.len();
    let mut segments: Vec<String> = Vec::new();
    let mut position = 0usize;
    while position < length {
        while position < length && is_trim_char(chars[position]) {
            position += 1;
        }
        if position >= length {
            break;
        }
        let limit = if segments.is_empty() {
            first_segment_chars.max(1)
        } else {
            segment_chars.max(1)
        };
        let mut cut = segment_cut(&chars, position, limit);
        if cut <= position {
            cut = length.min(position + 1);
        }
        let piece: String = chars[position..cut].iter().collect();
        let piece = trim(&piece).to_string();
        if !piece.is_empty() {
            segments.push(piece);
        }
        position = cut;
    }
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_markdown_and_urls() {
        let cleaned = clean_text(
            "**你好**，这是一条 Edge TTS 测试消息。[详情](https://example.com)\n\n```rust\nfn main() {}\n```\n\n- 第一项\n1. 第二项\n| a | b |\n|---|---|\n| c | d |\n> 引用",
        );
        assert_eq!(
            cleaned,
            "你好，这是一条 Edge TTS 测试消息。详情 第一项 第二项 a b c d 引用"
        );
    }

    #[test]
    fn cleans_control_characters_and_whitespace() {
        assert_eq!(clean_text("a\u{0001}b\t\tc\r\nd\u{007f}e"), "a b c d e");
    }

    #[test]
    fn truncation_prefers_sentence_then_word_then_hard_cut() {
        assert_eq!(truncate_chars("一二三。四五", 4), "一二三。");
        assert_eq!(truncate_chars("hello world again", 12), "hello world");
        assert_eq!(truncate_chars("abcdefghij", 5), "abcde");
        assert_eq!(truncate_chars("short", 10), "short");
        // Punctuation before the minimum keep length (40%) is ignored.
        assert_eq!(truncate_chars("a。bcdefghijklmnop", 10), "a。bcdefghi");
        assert_eq!(truncate_chars("a。bcdefghij", 5), "a。");
    }

    #[test]
    fn spoken_text_prepends_label_and_punctuation() {
        assert_eq!(
            build_spoken_text("**你好**世界", Some("测试"), 300),
            "测试。你好世界"
        );
        assert_eq!(
            build_spoken_text("你好世界", Some("标题："), 300),
            "标题：你好世界"
        );
        assert_eq!(build_spoken_text("   ", Some("测试"), 300), "");
        assert_eq!(build_spoken_text("正文", None, 300), "正文");
    }

    #[test]
    fn short_text_is_one_segment() {
        assert_eq!(split_spoken_segments("你好。"), vec!["你好。"]);
    }

    #[test]
    fn segments_cover_cleaned_spoken_text() {
        let spoken = build_spoken_text(
            "**你好**，这是一条 Edge TTS 测试消息。[详情](https://example.com)",
            Some("定时任务：热点速递"),
            300,
        );
        let segments = split_spoken_segments(&spoken);
        assert!(!segments.is_empty());
        let joined: String = segments.concat();
        let strip =
            |value: &str| -> String { value.chars().filter(|ch| !ch.is_whitespace()).collect() };
        assert_eq!(strip(&joined), strip(&spoken));
    }

    #[test]
    fn segment_limits_and_order() {
        let long_text = "市场早报：今天的重点新闻包括多个板块的变化，投资者需要关注成交量与政策消息。科技板块表现活跃，消费板块走势平稳，能源板块小幅调整。分析师建议保持关注，并根据自身情况谨慎决策。";
        let spoken = build_spoken_text(long_text, Some("定时任务：热点速递"), 300);
        let segments = split_spoken_segments(&spoken);
        assert!(segments.len() > 2);
        assert!(segments.iter().all(|segment| !segment.is_empty()));
        assert!(segments[0].chars().count() <= config::DEFAULT_FIRST_SEGMENT_CHARS as usize);
        for segment in &segments[1..] {
            assert!(segment.chars().count() <= config::DEFAULT_SEGMENT_CHARS as usize);
        }
        assert_eq!(segments.concat(), spoken);
    }

    #[test]
    fn whitespace_between_english_segments_is_preserved_as_words() {
        let spoken = "Hello world. This is a sentence with several words! And another sentence follows here.";
        let segments = split_spoken_segments(spoken);
        assert!(segments.len() > 1);
        assert_eq!(segments.join(" "), spoken);
        for segment in &segments {
            assert!(!segment.starts_with(' '));
            assert!(!segment.ends_with(' '));
        }
    }

    #[test]
    fn custom_limits_are_honored() {
        let spoken = "第一句。第二句。第三句。第四句。第五句。第六句。第七句。";
        let segments = split_spoken_segments_with(spoken, 10, 20);
        assert!(segments.len() > 1);
        assert!(segments[0].chars().count() <= 10);
    }

    #[test]
    fn summary_strategies_parse_aliases_and_reject_unknown() {
        assert_eq!(SummaryStrategy::parse(""), Some(SummaryStrategy::Truncate));
        assert_eq!(
            SummaryStrategy::parse("default"),
            Some(SummaryStrategy::Truncate)
        );
        assert_eq!(
            SummaryStrategy::parse("headtail"),
            Some(SummaryStrategy::HeadTail)
        );
        assert_eq!(
            SummaryStrategy::parse("key"),
            Some(SummaryStrategy::FirstKey)
        );
        assert_eq!(SummaryStrategy::parse("list"), Some(SummaryStrategy::Items));
        assert_eq!(SummaryStrategy::parse("AUTO"), Some(SummaryStrategy::Auto));
        assert_eq!(SummaryStrategy::parse("unknown"), None);
        assert_eq!(SummaryStrategy::HeadTail.as_str(), "head_tail");
    }

    #[test]
    fn summary_strategies_keep_legacy_truncate_and_bound_output() {
        let long = "第一句介绍背景信息。第二句给出关键结论：需要立即处理。第三句说明其他细节。第四句给出建议并提醒截止时间。第五句作为结尾。";
        let truncate = build_spoken_text_with(long, None, 30, SummaryStrategy::Truncate);
        assert_eq!(truncate, truncate_chars(&clean_text(long), 30));

        let head_tail = build_spoken_text_with(long, None, 30, SummaryStrategy::HeadTail);
        assert!(head_tail.chars().count() <= 30);
        assert!(head_tail.contains("……"));
        assert_ne!(head_tail, truncate);

        let first_key = build_spoken_text_with(long, None, 40, SummaryStrategy::FirstKey);
        assert!(first_key.chars().count() <= 40);
        assert!(first_key.contains("关键结论"));
    }

    #[test]
    fn item_summary_reads_markdown_lists_and_falls_back_for_prose() {
        let list = "# 今日事项\n\n- 第一项任务\n- 第二项提醒\n- 第三项内容\n";
        let items = build_spoken_text_with(list, None, 60, SummaryStrategy::Items);
        assert!(items.chars().count() <= 60);
        assert!(items.contains("第一项任务"));
        assert!(items.contains('；'));
        let auto = build_spoken_text_with(list, None, 60, SummaryStrategy::Auto);
        assert_eq!(auto, items);

        let prose = "第一句介绍背景信息。第二句给出关键结论：需要立即处理。第三句说明其他细节。";
        let auto_prose = build_spoken_text_with(prose, None, 40, SummaryStrategy::Auto);
        let first_key = build_spoken_text_with(prose, None, 40, SummaryStrategy::FirstKey);
        assert_eq!(auto_prose, first_key);
        assert!(auto_prose.chars().count() <= 40);
    }
}
