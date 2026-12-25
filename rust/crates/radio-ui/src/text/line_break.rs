//! Coupures de ligne d'Avalonia (`LineBreakEnumerator`, regles LB2 a LB31 de l'annexe 14 d'Unicode). Portage regle par regle : une coupure placee
//! ailleurs changerait la hauteur d'un texte, donc toute la mise en page qui suit.

use unicode_linebreak::{BreakClass, break_property};

/// Une coupure possible, en octets depuis le debut du texte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineBreak {
    /// Fin du texte a mesurer, espaces finales exclues.
    pub measure: usize,
    /// Debut de la ligne suivante.
    pub wrap: usize,
    /// Coupure imposee par un saut de ligne.
    pub required: bool,
}

/// Le caractere est un blanc au sens d'Avalonia : controle, format ou espace.
pub fn is_white_space(c: char) -> bool {
    c.is_control()
        || matches!(c,
            ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
            | '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
            | '\u{e0001}' | '\u{e0020}'..='\u{e007f}')
}

/// Le caractere termine une ligne.
pub fn is_break_char(c: char) -> bool {
    matches!(c, '\n' | '\u{b}' | '\u{c}' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// Guillemet ouvrant (categorie Pi).
fn is_initial_quote(c: char) -> bool {
    matches!(c, '«' | '‘' | '‛' | '“' | '‟' | '‹' | '⸂' | '⸄' | '⸉' | '⸌' | '⸜' | '⸠')
}

/// Guillemet fermant (categorie Pf).
fn is_final_quote(c: char) -> bool {
    matches!(c, '»' | '’' | '”' | '›' | '⸃' | '⸅' | '⸊' | '⸍' | '⸝' | '⸡')
}

/// Largeur est-asiatique pleine, demie ou large.
fn is_east_asian(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115f | 0x2329..=0x232a | 0x2e80..=0x303e | 0x3041..=0xa4cf | 0xa960..=0xa97f | 0xac00..=0xd7a3 | 0xf900..=0xfaff
        | 0xfe10..=0xfe19 | 0xfe30..=0xfe6f | 0xff00..=0xffdc | 0xffe0..=0xffee | 0x1f200..=0x1f64f | 0x1f680..=0x1f6ff
        | 0x1f900..=0x1f9ff | 0x20000..=0x3fffd)
}

#[derive(Clone, Copy)]
struct Unit {
    char: char,
    start: usize,
    length: usize,
    class: BreakClass,
    start_of_text: bool,
    end_of_text: bool,
    ignored: bool,
    inherited: bool,
}

const REPLACEMENT: char = '\u{fffd}';

const START: Unit = Unit {
    char: '\0',
    start: 0,
    length: 0,
    class: BreakClass::Unknown,
    start_of_text: true,
    end_of_text: false,
    ignored: false,
    inherited: false,
};

const END: Unit = Unit {
    start_of_text: false,
    end_of_text: true,
    ..START
};

fn class(c: char) -> BreakClass {
    match break_property(c as u32) {
        BreakClass::Ambiguous | BreakClass::Surrogate | BreakClass::Unknown | BreakClass::ComplexContext => BreakClass::Alphabetic,
        BreakClass::ConditionalJapaneseStarter => BreakClass::NonStarter,
        class => class,
    }
}

fn is_break(class: BreakClass) -> bool {
    matches!(
        class,
        BreakClass::Mandatory | BreakClass::LineFeed | BreakClass::CarriageReturn | BreakClass::NextLine
    )
}

fn peek_at(text: &str, index: usize) -> Unit {
    if text.is_empty() {
        return Unit {
            char: REPLACEMENT,
            start: index,
            class: BreakClass::Alphabetic,
            ..START
        };
    }
    let Some(char) = text.get(index..).and_then(|t| t.chars().next()) else {
        return END;
    };
    Unit {
        char,
        start: index,
        length: char.len_utf8(),
        class: class(char),
        start_of_text: index == 0,
        end_of_text: index + char.len_utf8() == text.len(),
        ignored: false,
        inherited: false,
    }
}

fn after(text: &str, unit: Unit) -> Unit {
    if unit.end_of_text {
        END
    } else {
        peek_at(text, unit.start + unit.length)
    }
}

fn before(text: &str, unit: Unit) -> Unit {
    if unit.start_of_text {
        return START;
    }
    match text[..unit.start].chars().next_back() {
        Some(c) => peek_at(text, unit.start - c.len_utf8()),
        None => END,
    }
}

fn class_after_spaces(text: &str, unit: Unit) -> BreakClass {
    let position = unit.start + unit.length;
    if position >= text.len() {
        return unit.class;
    }
    let mut last = BreakClass::Alphabetic;
    for c in text[position..].chars() {
        last = break_property(c as u32);
        if last != BreakClass::Space {
            break;
        }
    }
    last
}

/// Avancee et resultat d'une regle.
enum Rule {
    Pass,
    NoBreak,
    Break,
}

/// Les coupures d'un texte, dans l'ordre.
pub struct LineBreaks<'a> {
    text: &'a str,
    position: usize,
    current: Unit,
    previous: Unit,
    next: Option<Unit>,
    last_before_white_space: Unit,
    last_before_space: Unit,
    regional_indicators: i32,
    quotations: i32,
}

impl<'a> LineBreaks<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            position: 0,
            current: START,
            previous: START,
            next: None,
            last_before_white_space: START,
            last_before_space: START,
            regional_indicators: 0,
            quotations: 0,
        }
    }

    fn next_unit(&mut self) -> Unit {
        match self.next {
            Some(unit) => unit,
            None => {
                let unit = peek_at(self.text, self.position);
                self.next = Some(unit);
                unit
            }
        }
    }

    fn previous_unit(&mut self) -> Unit {
        if self.previous.ignored || self.previous.inherited {
            self.previous = self.last_before_white_space;
        }
        self.previous
    }

    fn read(&mut self) {
        self.previous = self.current;
        let next = self.next_unit();
        if !is_white_space(next.char) {
            self.last_before_white_space = next;
        }
        if next.class != BreakClass::Space {
            self.last_before_space = next;
        }
        self.current = next;
        self.position += next.length;
        self.next = None;
        if self.current.ignored {
            self.current.class = self.previous_unit().class;
            self.current.inherited = true;
        }
    }

    fn line_break(&mut self) -> LineBreak {
        let wrap = self.current.start + self.current.length;
        let measure = match self.current.class {
            BreakClass::Space | BreakClass::CarriageReturn | BreakClass::LineFeed => {
                let previous = self.previous_unit();
                let from = if previous.class == BreakClass::CarriageReturn {
                    previous.start
                } else {
                    wrap
                };
                self.prior_non_white_space(from)
            }
            _ => wrap,
        };
        LineBreak {
            measure,
            wrap,
            required: is_break(self.current.class),
        }
    }

    fn prior_non_white_space(&self, from: usize) -> usize {
        let mut text = &self.text[..from];
        if let Some(c) = text.chars().next_back()
            && is_break(break_property(c as u32))
        {
            text = &text[..text.len() - c.len_utf8()];
        }
        while let Some(c) = text.chars().next_back()
            && break_property(c as u32) == BreakClass::Space
        {
            text = &text[..text.len() - c.len_utf8()];
        }
        text.len()
    }

    /// Les regles, dans l'ordre d'Avalonia. La premiere qui decide l'emporte.
    fn rules(&mut self) -> bool {
        let rules: [fn(&mut Self) -> Rule; 6] = [
            Self::text_and_lines,
            Self::spaces_and_marks,
            Self::quotations_and_punctuation,
            Self::hyphens,
            Self::numbers,
            Self::scripts,
        ];
        for rule in rules {
            match rule(self) {
                Rule::Pass => {}
                Rule::NoBreak => return false,
                Rule::Break => return true,
            }
        }
        true
    }

    /// LB3 a LB7.
    fn text_and_lines(&mut self) -> Rule {
        if !self.current.inherited {
            if self.current.class == BreakClass::RegionalIndicator {
                self.regional_indicators += 1;
                if self.regional_indicators % 2 == 0 {
                    self.regional_indicators = 0;
                }
            }
            if self.current.class == BreakClass::Quotation {
                self.quotations += 1;
                if self.quotations % 2 == 0 {
                    self.quotations -= 2;
                }
            }
        }
        if self.current.end_of_text || self.current.class == BreakClass::Mandatory {
            return Rule::Break;
        }
        let next = self.next_unit().class;
        match self.current.class {
            BreakClass::CarriageReturn if next == BreakClass::LineFeed => return Rule::NoBreak,
            BreakClass::CarriageReturn | BreakClass::LineFeed | BreakClass::NextLine => return Rule::Break,
            _ => {}
        }
        if is_break(next) || matches!(next, BreakClass::Space | BreakClass::ZeroWidthSpace) {
            return Rule::NoBreak;
        }
        Rule::Pass
    }

    /// LB8 a LB12a.
    fn spaces_and_marks(&mut self) -> Rule {
        let next = self.next_unit();
        if self.last_before_space.class == BreakClass::ZeroWidthSpace && next.class != BreakClass::Space {
            return Rule::Break;
        }
        if self.current.class == BreakClass::ZeroWidthJoiner {
            return Rule::NoBreak;
        }
        let current = self.current.class;
        if !is_break(current)
            && !matches!(current, BreakClass::Space | BreakClass::ZeroWidthSpace)
            && matches!(next.class, BreakClass::CombiningMark | BreakClass::ZeroWidthJoiner)
        {
            self.next = Some(Unit { ignored: true, ..next });
            return Rule::NoBreak;
        }
        if current == BreakClass::CombiningMark {
            self.current.class = BreakClass::Alphabetic;
            self.current.inherited = true;
        }
        if next.class == BreakClass::CombiningMark {
            self.next = Some(Unit {
                class: BreakClass::Alphabetic,
                inherited: true,
                ..next
            });
        }
        let (current, next) = (self.current.class, self.next_unit().class);
        if next == BreakClass::WordJoiner || current == BreakClass::WordJoiner || current == BreakClass::NonBreakingGlue {
            return Rule::NoBreak;
        }
        if next == BreakClass::NonBreakingGlue && !matches!(current, BreakClass::Space | BreakClass::After | BreakClass::Hyphen) {
            return Rule::NoBreak;
        }
        Rule::Pass
    }

    /// LB13 a LB20.
    fn quotations_and_punctuation(&mut self) -> Rule {
        use BreakClass as C;
        let next = self.next_unit();
        let previous = self.previous_unit();
        let last = self.last_before_white_space;
        if matches!(next.class, C::ClosePunctuation | C::CloseParenthesis | C::Exclamation | C::Symbol) || last.class == C::OpenPunctuation
        {
            return Rule::NoBreak;
        }
        let blank = |class| matches!(class, C::NonBreakingGlue | C::Space | C::ZeroWidthSpace);
        if self.quotations > 0
            && last.class == C::Quotation
            && is_initial_quote(last.char)
            && (self.current.start_of_text
                || is_break(previous.class)
                || self.current.inherited
                || blank(self.current.class)
                || blank(previous.class)
                || before(self.text, last).class == C::OpenPunctuation
                || self.quotations - 1 > 0)
        {
            return Rule::NoBreak;
        }
        if next.class == C::Quotation && is_final_quote(next.char) {
            let after = after(self.text, next);
            if after.end_of_text
                || is_break(after.class)
                || matches!(
                    after.class,
                    C::Space
                        | C::NonBreakingGlue
                        | C::WordJoiner
                        | C::ClosePunctuation
                        | C::Quotation
                        | C::CloseParenthesis
                        | C::Exclamation
                        | C::InfixSeparator
                        | C::Symbol
                        | C::ZeroWidthSpace
                )
            {
                return Rule::NoBreak;
            }
        }
        if next.class == C::InfixSeparator {
            if self.current.class == C::Space && after(self.text, next).class == C::Numeric {
                return Rule::Break;
            }
            return Rule::NoBreak;
        }
        if matches!(last.class, C::ClosePunctuation | C::CloseParenthesis)
            && matches!(
                class_after_spaces(self.text, self.current),
                C::ConditionalJapaneseStarter | C::NonStarter
            )
        {
            return Rule::NoBreak;
        }
        if last.class == C::BeforeAndAfter && class_after_spaces(self.text, self.current) == C::BeforeAndAfter {
            return Rule::NoBreak;
        }
        if self.current.class == C::Space {
            return Rule::Break;
        }
        if next.class == C::Quotation {
            let after = after(self.text, next);
            if !is_initial_quote(next.char) || !is_east_asian(last.char) || !is_east_asian(after.char) || after.end_of_text {
                return Rule::NoBreak;
            }
        }
        if last.class == C::Quotation && !is_initial_quote(last.char) {
            return Rule::NoBreak;
        }
        if self.last_before_space.class == C::Quotation {
            let before = before(self.text, self.last_before_space);
            if !is_east_asian(next.char) || before.start_of_text || !is_east_asian(before.char) {
                return Rule::NoBreak;
            }
        }
        if self.current.class == C::Contingent || next.class == C::Contingent {
            return Rule::Break;
        }
        Rule::Pass
    }

    /// LB20a a LB22.
    fn hyphens(&mut self) -> Rule {
        use BreakClass as C;
        let next = self.next_unit().class;
        let previous = self.previous_unit();
        let last = self.last_before_white_space;
        let opens = previous.start_of_text
            || is_break(previous.class)
            || matches!(previous.class, C::Space | C::ZeroWidthSpace | C::Contingent | C::NonBreakingGlue);
        if opens && next == C::Alphabetic && (last.class == C::Hyphen || last.char == '\u{2010}') {
            return Rule::NoBreak;
        }
        if next != C::HebrewLetter
            && previous.class == C::HebrewLetter
            && matches!(self.current.class, C::Hyphen | C::After)
            && !is_east_asian(self.current.char)
        {
            return Rule::NoBreak;
        }
        if matches!(next, C::After | C::Hyphen | C::NonStarter | C::Inseparable)
            || self.current.class == C::Before
            || (self.current.class == C::Symbol && next == C::HebrewLetter)
        {
            return Rule::NoBreak;
        }
        Rule::Pass
    }

    /// LB23 a LB25.
    fn numbers(&mut self) -> Rule {
        use BreakClass as C;
        let letter = |class| matches!(class, C::Alphabetic | C::HebrewLetter);
        let ideographic = |class| matches!(class, C::Ideographic | C::EmojiBase | C::EmojiModifier);
        let affix = |class| matches!(class, C::Prefix | C::Postfix);
        let separator = |class| matches!(class, C::Symbol | C::InfixSeparator);
        let next = self.next_unit();
        let previous = self.previous_unit();
        let current = self.current.class;
        if (letter(current) && next.class == C::Numeric)
            || (current == C::Numeric && letter(next.class))
            || (current == C::Prefix && ideographic(next.class))
            || (next.class == C::Postfix && ideographic(current))
            || (affix(current) && letter(next.class))
            || (letter(current) && affix(next.class))
        {
            return Rule::NoBreak;
        }
        // LB25 : « 1 200,50 € » reste d'un seul tenant.
        let joined = match (current, next.class) {
            (C::Numeric, C::Prefix | C::Postfix | C::Numeric) => true,
            (C::Symbol | C::InfixSeparator, C::Prefix | C::Postfix | C::Numeric) => previous.class == C::Numeric,
            (C::ClosePunctuation, C::Prefix | C::Postfix) => previous.class == C::Numeric,
            (C::CloseParenthesis, C::Prefix) => {
                previous.class == C::Numeric || (separator(previous.class) && before(self.text, previous).class == C::Numeric)
            }
            _ => false,
        };
        if joined {
            return Rule::NoBreak;
        }
        if affix(current) {
            if next.class == C::Numeric {
                return Rule::NoBreak;
            }
            if next.class == C::OpenPunctuation {
                let first = after(self.text, next);
                if first.class == C::Numeric || (first.class == C::InfixSeparator && after(self.text, first).class == C::Numeric) {
                    return Rule::NoBreak;
                }
            }
        }
        if matches!(current, C::Hyphen | C::InfixSeparator) && next.class == C::Numeric {
            return Rule::NoBreak;
        }
        Rule::Pass
    }

    /// LB26 a LB31. LB28a (ecritures brahmiques) n'est pas porte : la table de classes ne connait pas ses classes.
    fn scripts(&mut self) -> Rule {
        use BreakClass as C;
        let letter = |class| matches!(class, C::Alphabetic | C::HebrewLetter);
        let hangul = |class| {
            matches!(
                class,
                C::HangulLJamo | C::HangulVJamo | C::HangulTJamo | C::HangulLvSyllable | C::HangulLvtSyllable
            )
        };
        let next = self.next_unit();
        let current = self.current;
        let joined = match (current.class, next.class) {
            (C::HangulLJamo, C::HangulLJamo | C::HangulVJamo | C::HangulLvSyllable | C::HangulLvtSyllable) => true,
            (C::HangulVJamo | C::HangulLvSyllable, C::HangulVJamo | C::HangulTJamo) => true,
            (C::HangulTJamo | C::HangulLvtSyllable, C::HangulTJamo) => true,
            (current, C::Postfix) if hangul(current) => true,
            (C::Prefix, next) if hangul(next) => true,
            (C::Alphabetic | C::HebrewLetter | C::InfixSeparator, next) if letter(next) => true,
            (C::Alphabetic | C::HebrewLetter | C::Numeric, C::OpenPunctuation) => !is_east_asian(next.char),
            (C::CloseParenthesis, C::Alphabetic | C::HebrewLetter | C::Numeric) => !is_east_asian(current.char),
            (_, C::RegionalIndicator) => self.regional_indicators == 1,
            (C::EmojiBase, C::EmojiModifier) => true,
            _ => false,
        };
        if joined { Rule::NoBreak } else { Rule::Break }
    }
}

impl Iterator for LineBreaks<'_> {
    type Item = LineBreak;

    fn next(&mut self) -> Option<LineBreak> {
        if self.current.end_of_text || self.text.is_empty() {
            return None;
        }
        loop {
            self.read();
            if self.rules() {
                return Some(self.line_break());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cuts(text: &str) -> Vec<&str> {
        let mut start = 0;
        LineBreaks::new(text)
            .map(|b| {
                let part = &text[start..b.wrap];
                start = b.wrap;
                part
            })
            .collect()
    }

    #[test]
    fn french_text_breaks_where_a_reader_expects() {
        assert_eq!(cuts("à l’antenne, « été »"), ["à ", "l’antenne, ", "« ", "été »"]);
        assert_eq!(cuts("Peut-être 12,5 % (max.)"), ["Peut-", "être ", "12,5 ", "% ", "(max.)"]);
        assert_eq!(cuts("un\ndeux"), ["un\n", "deux"]);
    }

    #[test]
    fn trailing_spaces_are_not_measured() {
        let first = LineBreaks::new("bonjour  à").next().unwrap();
        assert_eq!((first.measure, first.wrap, first.required), (7, 9, false));
        assert_eq!(LineBreaks::new("").count(), 0);
    }
}
