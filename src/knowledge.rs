//! Shared matching for Marie's verified knowledge bases (California law,
//! motorcycle rider aids). Entries are short and few, so a small keyword
//! ranking that runs locally in microseconds is enough, and its strict match
//! rule means an off-topic question gets "no match" rather than a wrong answer.
//! Each entry is tokenised once ([`Indexed`]), so a lookup only tokenises the
//! question.

use std::collections::HashSet;

/// Words that carry no meaning for matching. Each knowledge base adds its own
/// domain words ("law", "motorcycle") through `extra_stop_words`.
const STOP_WORDS: [&str; 30] = [
    "a", "an", "the", "is", "are", "am", "i", "my", "me", "can", "do", "does", "it", "in", "on", "of", "to", "for",
    "and", "or", "what", "whats", "how", "if", "be", "with", "at", "by", "about", "you",
];

/// The meaningful lower-case words of `text`.
pub fn words(text: &str, extra_stop_words: &[&str]) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.len() > 1 && !STOP_WORDS.contains(word) && !extra_stop_words.contains(word))
        .map(str::to_owned)
        .collect()
}

/// Lower-case with single spaces and no punctuation, so "consent to a search?"
/// still contains the keyword "consent to a search".
pub fn normalize_spaces(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The searchable parts of one knowledge entry.
pub struct Searchable<'a> {
    /// Phrases a rider might say; a whole phrase in the question is strong evidence.
    pub keywords: &'a [String],
    /// The entry's name or topic.
    pub title: &'a str,
    /// Longer description text; weak evidence only.
    pub body: &'a str,
    /// Exact identifiers (code sections like "27400") that match outright.
    pub exact: &'a [String],
}

/// Simple plural folding so "helmets" finds "helmet" and "fuse boxes" finds
/// "fuse box". Applied to questions and entries alike, so it only has to be
/// consistent, not linguistically right.
pub fn singular(word: String) -> String {
    if word.len() > 4 && word.ends_with("es") && (word.ends_with("xes") || word.ends_with("ches") || word.ends_with("shes")) {
        word[..word.len() - 2].to_owned()
    } else if word.len() > 3 && word.ends_with('s') && !word.ends_with("ss") && !word.ends_with("us") {
        word[..word.len() - 1].to_owned()
    } else {
        word
    }
}

/// `words`, with plurals folded: the terms entries and questions are matched on.
pub fn terms(text: &str, extra_stop_words: &[&str]) -> Vec<String> {
    words(text, extra_stop_words).into_iter().map(singular).collect()
}

/// Code-section numbers in a citation ("CVC 27800 and 27803" -> 27800, 27803),
/// for questions that name the section. Years (2026) are left out.
pub fn section_numbers(citation: &str) -> Vec<String> {
    citation
        .split(|c: char| !c.is_ascii_digit())
        .filter(|digits| digits.len() >= 4)
        .filter(|digits| !(digits.len() == 4 && (1990..=2099).contains(&digits.parse::<u32>().unwrap_or(0))))
        .map(str::to_owned)
        .collect()
}

/// A rider's question, prepared once per lookup.
pub struct Query {
    /// Normalised question padded with spaces, for whole-phrase matches.
    padded: String,
    /// Meaningful words (plurals folded), in order, repeats kept.
    terms: Vec<String>,
    /// Plain words, for exact identifiers.
    words: Vec<String>,
}

impl Query {
    pub fn new(question: &str, extra_stop_words: &[&str]) -> Self {
        Self {
            padded: format!(" {} ", normalize_spaces(question)),
            terms: terms(question, extra_stop_words),
            words: words(question, extra_stop_words),
        }
    }
}

/// One entry, tokenised once at startup instead of on every question.
pub struct Indexed {
    /// Keyword phrases, normalised and padded (" lane splitting "), with their word counts.
    phrases: Vec<(String, u32)>,
    keyword_terms: HashSet<String>,
    title_terms: HashSet<String>,
    body_terms: HashSet<String>,
    exact: Vec<String>,
}

impl Indexed {
    pub fn new(entry: &Searchable, extra_stop_words: &[&str]) -> Self {
        let phrases = entry
            .keywords
            .iter()
            .map(|keyword| normalize_spaces(keyword))
            .filter(|keyword| !keyword.is_empty())
            .map(|keyword| {
                let count = keyword.split_whitespace().count() as u32;
                (format!(" {keyword} "), count)
            })
            .collect();
        let set = |text: &str| terms(text, extra_stop_words).into_iter().collect::<HashSet<_>>();
        Self {
            phrases,
            keyword_terms: set(&entry.keywords.join(" ")),
            title_terms: set(entry.title),
            body_terms: set(entry.body),
            exact: entry.exact.iter().filter(|exact| !exact.is_empty()).cloned().collect(),
        }
    }

    /// Ranks this entry for a question. Keyword phrases weigh most, then the
    /// title, then the body; an exact identifier wins outright.
    ///
    /// An entry only counts as a match on real evidence: a whole keyword
    /// phrase in the question, an exact identifier, or at least two different
    /// question words found in its keywords or title. Returns `None` otherwise.
    pub fn score(&self, query: &Query) -> Option<u32> {
        let mut total = 0;
        let mut phrase_hit = false;
        for (phrase, count) in &self.phrases {
            if query.padded.contains(phrase.as_str()) {
                total += 6 + count * 2;
                phrase_hit = true;
            }
        }
        let exact_hit = query.words.iter().any(|word| self.exact.contains(word));
        if exact_hit {
            total += 50;
        }
        let mut distinct = 0;
        for term in &query.terms {
            let in_keywords = self.keyword_terms.contains(term);
            let in_title = self.title_terms.contains(term);
            if in_keywords {
                total += 3;
            }
            if in_title {
                total += 2;
            }
            if self.body_terms.contains(term) {
                total += 1;
            }
            if in_keywords || in_title {
                distinct += 1;
            }
        }
        (phrase_hit || exact_hit || distinct >= 2).then_some(total)
    }
}

/// The best entries for a question, best first: at most `max`, and only
/// those scoring at least half as well as the best one, so Marie isn't sent
/// (and doesn't read through) entries that barely matched.
pub fn best<'a, T>(scored: impl Iterator<Item = (u32, &'a T)>, max: usize) -> Vec<&'a T> {
    let mut ranked: Vec<(u32, &T)> = scored.collect();
    // Stable, so equal scores keep the knowledge file's order.
    ranked.sort_by_key(|(points, _)| std::cmp::Reverse(*points));
    let top = ranked.first().map_or(0, |(points, _)| *points);
    ranked.into_iter().take(max).take_while(|(points, _)| points * 2 >= top).map(|(_, entry)| entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_match_whole_words_only() {
        let keywords = vec!["abs".to_owned()];
        let entry = Indexed::new(&Searchable { keywords: &keywords, title: "", body: "", exact: &[] }, &[]);
        assert!(entry.score(&Query::new("is abs on", &[])).is_some());
        assert!(entry.score(&Query::new("absolutely not", &[])).is_none());
        assert!(entry.score(&Query::new("Is ABS on?", &[])).is_some());
    }

    #[test]
    fn one_shared_everyday_word_is_not_a_match() {
        let keywords = vec!["near a school".to_owned()];
        let entry = Indexed::new(&Searchable { keywords: &keywords, title: "School zone speed", body: "", exact: &[] }, &[]);
        assert_eq!(entry.score(&Query::new("best pizza near me", &[])), None);
        assert!(entry.score(&Query::new("speed near a school?", &[])).is_some());
    }

    #[test]
    fn plurals_match_singular_entries() {
        let keywords = vec!["helmet law".to_owned()];
        let entry = Indexed::new(&Searchable { keywords: &keywords, title: "Helmet required", body: "", exact: &[] }, &[]);
        assert!(entry.score(&Query::new("are helmets required", &[])).is_some());
        assert_eq!(singular("boxes".into()), "box");
        assert_eq!(singular("abs".into()), "abs");
        assert_eq!(singular("status".into()), "status");
    }

    #[test]
    fn section_numbers_skip_years_and_short_numbers() {
        assert_eq!(section_numbers("CVC 27800 and 27803; DMV Motorcycle Handbook"), ["27800", "27803"]);
        assert_eq!(section_numbers("CVC 22348(b)"), ["22348"]);
        assert_eq!(section_numbers("CVC 2400; CHP Highway Patrol Manual 100.67"), ["2400"]);
        assert!(section_numbers("2026 Uniform Bail and Penalty Schedule").is_empty());
    }

    #[test]
    fn only_entries_close_to_the_best_are_returned() {
        let entries = ["a", "b", "c", "d"];
        let scored = [(20, &entries[0]), (9, &entries[1]), (12, &entries[2]), (10, &entries[3])];
        assert_eq!(best(scored.into_iter(), 3), [&"a", &"c", &"d"]);
        assert_eq!(best(scored.into_iter(), 1), [&"a"]);
        assert!(best(std::iter::empty::<(u32, &&str)>(), 3).is_empty());
    }
}
