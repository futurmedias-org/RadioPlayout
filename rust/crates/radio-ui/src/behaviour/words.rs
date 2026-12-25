//! Mots d'un texte, pour les deplacements et les selections : portage de `StringUtils`. Les positions sont en octets.

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Other,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() {
        Class::Word
    } else {
        Class::Other
    }
}

fn is_line_end(c: char) -> bool {
    matches!(c, '\r' | '\n')
}

fn before(text: &str, index: usize) -> Option<char> {
    text[..index].chars().next_back()
}

fn after(text: &str, index: usize) -> Option<char> {
    text[index..].chars().next()
}

/// Recule tant que les caracteres sont d'une classe, sans passer `begin`.
fn skip_back(text: &str, begin: usize, from: usize, wanted: Class) -> usize {
    begin + text[begin..from].trim_end_matches(|c| class(c) == wanted).len()
}

/// Avance tant que les caracteres sont d'une classe, sans passer `end`.
fn skip(text: &str, from: usize, end: usize, wanted: Class) -> usize {
    end - text[from..end].trim_start_matches(|c| class(c) == wanted).len()
}

/// Debut du mot precedent ; au debut d'une ligne, fin de la ligne d'avant.
pub(super) fn previous_word(text: &str, cursor: usize) -> usize {
    let cursor = cursor.min(text.len());
    let begin = text[..cursor].rfind(is_line_end).map_or(0, |index| index + 1);
    if begin == cursor {
        let newline = if text[..cursor].ends_with("\r\n") { 2 } else { 1 };
        return cursor.saturating_sub(newline);
    }
    let Some(last) = before(text, cursor).map(class) else { return 0 };
    let start = skip_back(text, begin, cursor, last);
    match before(text, start) {
        Some(c) if last == Class::Space && start > begin => skip_back(text, begin, start, class(c)),
        _ => start,
    }
}

/// Fin du mot suivant ; a la fin d'une ligne, debut de la suivante.
pub(super) fn next_word(text: &str, cursor: usize) -> usize {
    if cursor >= text.len() {
        return cursor;
    }
    let end = text[cursor..].find(is_line_end).map_or(text.len(), |index| cursor + index);
    if cursor == end {
        let newline = if text[end..].starts_with("\r\n") { 2 } else { 1 };
        return end + newline;
    }
    let start = skip(text, cursor, end, Class::Space);
    match after(text, start) {
        Some(c) if start < end => skip(text, start, end, class(c)),
        _ => start,
    }
}

/// Vrai si un mot commence ici : une lettre, un chiffre, un tiret, une ouverture ou un signe apres un blanc.
pub(super) fn is_start_of_word(text: &str, index: usize) -> bool {
    const STARTS: &str = "-‐‑‒–—―«‘“‛‟‹([{‚„$¢£¤¥€+<=>|~¬±×÷→−";
    match before(text, index) {
        _ if index >= text.len() => return false,
        Some(c) if !c.is_whitespace() => return false,
        Some(c) if is_line_end(c) => return true,
        _ => {}
    }
    after(text, index).is_some_and(|c| c.is_alphanumeric() || STARTS.contains(c))
}

/// Vrai si un mot finit ici : la fin du texte, ou un blanc.
pub(super) fn is_end_of_word(text: &str, index: usize) -> bool {
    after(text, index.min(text.len())).is_none_or(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_stop_at_spaces_punctuation_and_lines() {
        let text = "Bonjour, à tous\r\nles auditeurs";
        let mut stops = vec![0];
        while *stops.last().unwrap() < text.len() {
            stops.push(next_word(text, *stops.last().unwrap()));
        }
        let words: Vec<&str> = stops.windows(2).map(|w| &text[w[0]..w[1]]).collect();
        assert_eq!(words, ["Bonjour", ",", " à", " tous", "\r\n", "les", " auditeurs"]);

        let mut stops = vec![text.len()];
        while *stops.last().unwrap() > 0 {
            stops.push(previous_word(text, *stops.last().unwrap()));
        }
        let words: Vec<&str> = stops.windows(2).map(|w| &text[w[1]..w[0]]).collect();
        assert_eq!(words, ["auditeurs", "les ", "\r\n", "tous", "à ", ", ", "Bonjour"]);
    }

    #[test]
    fn word_edges() {
        assert!(is_start_of_word("a b", 2) && !is_start_of_word("ab", 1) && !is_start_of_word("a ,", 2));
        assert!(is_end_of_word("a b", 1) && is_end_of_word("a", 1) && !is_end_of_word("ab", 1));
    }
}
