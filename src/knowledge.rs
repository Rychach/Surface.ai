//! Shared matching for Marie's verified knowledge bases (California law,
//! motorcycle rider aids). Entries are short and few, so a small keyword
//! ranking that runs locally in microseconds is enough, and its strict match
//! rule means an off-topic question gets "no match" rather than a wrong answer.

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
    /// Exact identifiers (a code section like "27400") that match outright.
    pub exact: Option<&'a str>,
}

/// Ranks one entry for a question. Keyword phrases weigh most, then the
/// title, then the body; an exact identifier wins outright.
///
/// An entry only counts as a match on real evidence: a whole keyword phrase
/// in the question, an exact identifier, or at least two different question
/// words found in its keywords or title. Returns `None` otherwise.
pub fn score(question: &str, question_words: &[String], entry: &Searchable, extra_stop_words: &[&str]) -> Option<u32> {
    let question_lower = normalize_spaces(question);
    let mut total = 0;
    let mut phrase_hit = false;
    for keyword in entry.keywords {
        let keyword = normalize_spaces(keyword);
        if !keyword.is_empty() && contains_phrase(&question_lower, &keyword) {
            total += 6 + keyword.split_whitespace().count() as u32 * 2;
            phrase_hit = true;
        }
    }
    let exact_hit = entry
        .exact
        .filter(|exact| !exact.is_empty())
        .is_some_and(|exact| question_words.iter().any(|word| word == exact));
    if exact_hit {
        total += 50;
    }
    let keyword_words = words(&entry.keywords.join(" "), extra_stop_words);
    let title_words = words(entry.title, extra_stop_words);
    let body_words = words(entry.body, extra_stop_words);
    let mut distinct = 0;
    for word in question_words {
        let in_keywords = keyword_words.contains(word);
        let in_title = title_words.contains(word);
        if in_keywords {
            total += 3;
        }
        if in_title {
            total += 2;
        }
        if body_words.contains(word) {
            total += 1;
        }
        if in_keywords || in_title {
            distinct += 1;
        }
    }
    (phrase_hit || exact_hit || distinct >= 2).then_some(total)
}

/// Whole-word phrase containment: "abs" matches "is abs on" but not "absolutely".
fn contains_phrase(haystack: &str, phrase: &str) -> bool {
    let padded = format!(" {haystack} ");
    padded.contains(&format!(" {phrase} "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_match_whole_words_only() {
        assert!(contains_phrase("is abs on", "abs"));
        assert!(!contains_phrase("absolutely not", "abs"));
        assert!(contains_phrase("consent to a search", "consent to a search"));
    }

    #[test]
    fn one_shared_everyday_word_is_not_a_match() {
        let keywords = vec!["near a school".to_owned()];
        let entry = Searchable { keywords: &keywords, title: "School zone speed", body: "", exact: None };
        let question = "best pizza near me";
        assert_eq!(score(question, &words(question, &[]), &entry, &[]), None);
    }
}
