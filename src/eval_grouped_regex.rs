//! Bounded evaluation-pattern matcher with no backtracking or executable code.
//! The legacy compiler keeps its historical syntax; the grouped dialect adds
//! explicit alternation and groups. Both compile to the same small NFA.
use super::{Atom, MAX_REGEX, Token, atom_matches};
use crate::model::{Error, Result};

const MAX_DEPTH: usize = 16;
const MAX_TEXT: usize = 32_768;
const MAX_WORK: usize = 4_000_000;

#[derive(Clone, Copy)]
enum Repeat {
    Once,
    Optional,
    Star,
    Plus,
}

enum Expression {
    Atom(Atom),
    Sequence(Vec<Expression>),
    Choice(Vec<Expression>),
    Repeated(Box<Expression>, Repeat),
}

struct Parser {
    chars: Vec<char>,
    at: usize,
}

fn invalid(message: &str) -> Error {
    Error::Invalid(message.into())
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn take(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.at += 1;
        Some(ch)
    }

    fn choice(&mut self, depth: usize) -> Result<Expression> {
        let mut choices = vec![self.sequence(depth)?];
        while self.peek() == Some('|') {
            let _ = self.take();
            choices.push(self.sequence(depth)?);
        }
        Ok(if choices.len() == 1 {
            choices.pop().expect("nonempty choices")
        } else {
            Expression::Choice(choices)
        })
    }

    fn sequence(&mut self, depth: usize) -> Result<Expression> {
        let mut sequence = Vec::new();
        while self.peek().is_some_and(|ch| !matches!(ch, ')' | '|')) {
            let atom = self.atom(depth)?;
            let repeat = match self.peek() {
                Some('?') => Repeat::Optional,
                Some('*') => Repeat::Star,
                Some('+') => Repeat::Plus,
                _ => Repeat::Once,
            };
            if matches!(repeat, Repeat::Once) {
                sequence.push(atom);
            } else {
                if matches!(atom, Expression::Atom(Atom::Start | Atom::End)) {
                    return Err(invalid("regex anchor cannot be quantified"));
                }
                let _ = self.take();
                sequence.push(Expression::Repeated(Box::new(atom), repeat));
            }
        }
        if sequence.is_empty() {
            return Err(invalid("regex empty group or alternative is unsupported"));
        }
        Ok(if sequence.len() == 1 {
            sequence.pop().expect("nonempty sequence")
        } else {
            Expression::Sequence(sequence)
        })
    }

    fn atom(&mut self, depth: usize) -> Result<Expression> {
        let ch = self
            .take()
            .ok_or_else(|| invalid("regex expected an atom"))?;
        let atom = match ch {
            '(' => {
                if depth >= MAX_DEPTH {
                    return Err(invalid("regex grouping exceeds 16 levels"));
                }
                let inner = self.choice(depth + 1)?;
                if self.take() != Some(')') {
                    return Err(invalid("regex group is not closed"));
                }
                return Ok(inner);
            }
            '.' => Atom::Any,
            '^' => Atom::Start,
            '$' => Atom::End,
            '[' => self.class()?,
            '\\' => self.escape()?,
            ')' | '|' | '*' | '+' | '?' | '{' | '}' | ']' => {
                return Err(invalid("unsupported or misplaced regex metacharacter"));
            }
            other => Atom::Literal(other),
        };
        Ok(Expression::Atom(atom))
    }

    fn escape(&mut self) -> Result<Atom> {
        Ok(match self.take() {
            Some('d') => class(false, vec![('0', '9')]),
            Some('w') => class(false, vec![('0', '9'), ('A', 'Z'), ('a', 'z'), ('_', '_')]),
            Some('s') => class(false, vec![(' ', ' '), ('\t', '\t'), ('\n', '\n')]),
            Some('n') => Atom::Literal('\n'),
            Some('r') => Atom::Literal('\r'),
            Some('t') => Atom::Literal('\t'),
            Some(ch) if ch.is_ascii_punctuation() => Atom::Literal(ch),
            _ => return Err(invalid("unsupported regex escape")),
        })
    }

    fn class_char(&mut self) -> Result<char> {
        match self.take() {
            Some('\\') => match self.take() {
                Some(ch) if ch.is_ascii_punctuation() => Ok(ch),
                Some('n') => Ok('\n'),
                Some('r') => Ok('\r'),
                Some('t') => Ok('\t'),
                _ => Err(invalid("unsupported escape in regex character class")),
            },
            Some(ch) => Ok(ch),
            None => Err(invalid("unterminated regex character class")),
        }
    }

    fn class(&mut self) -> Result<Atom> {
        let negated = self.peek() == Some('^');
        if negated {
            let _ = self.take();
        }
        let mut ranges = Vec::new();
        while self.peek().is_some_and(|ch| ch != ']') {
            let start = self.class_char()?;
            if self.peek() == Some('-') && self.chars.get(self.at + 1) != Some(&']') {
                let _ = self.take();
                let end = self.class_char()?;
                if end < start {
                    return Err(invalid("reversed regex character class range"));
                }
                ranges.push((start, end));
            } else {
                ranges.push((start, start));
            }
        }
        if self.take() != Some(']') || ranges.is_empty() {
            return Err(invalid("empty or unterminated regex character class"));
        }
        Ok(class(negated, ranges))
    }
}

fn class(negated: bool, chars: Vec<(char, char)>) -> Atom {
    Atom::Class { negated, chars }
}

enum State {
    Accept,
    Consume(Atom, usize),
    Start(usize),
    End(usize),
    Split(usize, usize),
}

pub(super) struct Program {
    states: Vec<State>,
    start: usize,
}

impl Program {
    fn new() -> Self {
        Self {
            states: vec![State::Accept],
            start: 0,
        }
    }

    fn add(&mut self, state: State) -> usize {
        let index = self.states.len();
        self.states.push(state);
        index
    }

    fn link(&mut self, expression: Expression, next: usize) -> usize {
        match expression {
            Expression::Atom(Atom::Start) => self.add(State::Start(next)),
            Expression::Atom(Atom::End) => self.add(State::End(next)),
            Expression::Atom(atom) => self.add(State::Consume(atom, next)),
            Expression::Sequence(sequence) => sequence
                .into_iter()
                .rev()
                .fold(next, |tail, item| self.link(item, tail)),
            Expression::Choice(choices) => {
                let mut choices = choices.into_iter();
                let first = choices.next().expect("nonempty choices");
                let mut head = self.link(first, next);
                for choice in choices {
                    let other = self.link(choice, next);
                    head = self.add(State::Split(head, other));
                }
                head
            }
            Expression::Repeated(inner, Repeat::Optional) => {
                let body = self.link(*inner, next);
                self.add(State::Split(body, next))
            }
            Expression::Repeated(inner, repeat @ (Repeat::Star | Repeat::Plus)) => {
                // Reserve the split first so the body's continuation can loop back.
                let split = self.add(State::Accept);
                let body = self.link(*inner, split);
                self.states[split] = State::Split(body, next);
                if matches!(repeat, Repeat::Star) {
                    split
                } else {
                    body
                }
            }
            Expression::Repeated(inner, Repeat::Once) => self.link(*inner, next),
        }
    }

    pub(super) fn grouped(pattern: &str) -> Result<Self> {
        if pattern.is_empty() || pattern.len() > MAX_REGEX {
            return Err(invalid("regex pattern must contain 1 to 256 bytes"));
        }
        let mut parser = Parser {
            chars: pattern.chars().collect(),
            at: 0,
        };
        let expression = parser.choice(0)?;
        if parser.peek().is_some() {
            return Err(invalid("unmatched regex closing group"));
        }
        let mut program = Self::new();
        program.start = program.link(expression, 0);
        Ok(program)
    }

    pub(super) fn legacy(tokens: Vec<Token>) -> Self {
        let sequence = tokens
            .into_iter()
            .map(|token| {
                let repeat = match (token.min, token.max) {
                    (0, 1) => Repeat::Optional,
                    (0, _) => Repeat::Star,
                    (1, usize::MAX) => Repeat::Plus,
                    _ => Repeat::Once,
                };
                let atom = Expression::Atom(token.atom);
                Expression::Repeated(Box::new(atom), repeat)
            })
            .collect();
        let mut program = Self::new();
        program.start = program.link(Expression::Sequence(sequence), 0);
        program
    }

    /// Adds epsilon-reachable states exactly once at this text position.
    fn activate(
        &self,
        seed: usize,
        position: usize,
        length: usize,
        active: &mut [bool],
        pending: &mut Vec<usize>,
        work: &mut usize,
    ) -> Result<()> {
        pending.push(seed);
        while let Some(index) = pending.pop() {
            charge(work, 1)?;
            if active[index] {
                continue;
            }
            active[index] = true;
            match self.states[index] {
                State::Split(left, right) => {
                    pending.push(left);
                    pending.push(right);
                }
                State::Start(next) if position == 0 => pending.push(next),
                State::End(next) if position == length => pending.push(next),
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn is_match(&self, text: &str) -> Result<bool> {
        let chars: Vec<char> = text.chars().take(MAX_TEXT + 1).collect();
        if chars.len() > MAX_TEXT {
            return Err(invalid("regex input exceeds 32768 characters"));
        }
        let mut current = vec![false; self.states.len()];
        let mut next = current.clone();
        let mut pending = Vec::new();
        let mut work = 0;
        for position in 0..=chars.len() {
            // Start at every position for unanchored search, sharing state sets.
            self.activate(
                self.start,
                position,
                chars.len(),
                &mut current,
                &mut pending,
                &mut work,
            )?;
            if current[0] {
                return Ok(true);
            }
            let Some(ch) = chars.get(position).copied() else {
                break;
            };
            charge(&mut work, self.states.len())?;
            next.fill(false);
            for (index, state) in self.states.iter().enumerate() {
                if !current[index] {
                    continue;
                }
                if let State::Consume(atom, target) = state {
                    if let Atom::Class { chars, .. } = atom {
                        charge(&mut work, chars.len())?;
                    }
                    if atom_matches(atom, ch) {
                        self.activate(
                            *target,
                            position + 1,
                            chars.len(),
                            &mut next,
                            &mut pending,
                            &mut work,
                        )?;
                    }
                }
            }
            std::mem::swap(&mut current, &mut next);
        }
        Ok(false)
    }
}

fn charge(work: &mut usize, amount: usize) -> Result<()> {
    *work = work.saturating_add(amount);
    if *work > MAX_WORK {
        return Err(invalid("regex evaluation work limit exceeded"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_patterns_support_alternation_and_repeated_groups() {
        for (pattern, text) in [
            ("^(red|blue)+$", "redbluered"),
            ("a(b|c)?d", "xxadyy"),
            ("(ab|cd)*e", "abcdabe"),
            ("^(x|[a-z]+)\\d+$", "hello42"),
            ("(ab?)*$", "ababa"),
            ("\\(red\\|blue\\)", "(red|blue)"),
        ] {
            assert!(Program::grouped(pattern).unwrap().is_match(text).unwrap());
        }
        for (pattern, text) in [
            ("^(red|blue)+$", "redgreen"),
            ("^a(b|c)?d$", "abbd"),
            ("^(a|b)+$", "abc"),
            ("^a.$", "a\n"),
        ] {
            assert!(!Program::grouped(pattern).unwrap().is_match(text).unwrap());
        }
    }

    #[test]
    fn unsupported_syntax_is_refused_not_misinterpreted() {
        for pattern in [
            "(a", "a)", "a||b", "()", "(?=a)", "(a)\\1", "a{2}", "a**",
            "[z-a]", "[\\d]", "\\b", "^*",
        ] {
            assert!(Program::grouped(pattern).is_err(), "{pattern}");
        }
    }

    #[test]
    fn no_backtracking_explosion_and_exhaustion_is_an_error() {
        let program = Program::grouped("^(a|aa)*b$").unwrap();
        assert!(!program.is_match(&"a".repeat(8_000)).unwrap());
        let long = "a".repeat(MAX_TEXT + 1);
        assert!(program.is_match(&long).is_err());
        let large = Program::grouped(&"a?".repeat(120)).unwrap();
        // It matches the empty string, so a large input that fits is cheap.
        assert!(large.is_match(&"x".repeat(MAX_TEXT)).unwrap());
        let costly = Program::grouped(&format!("{}z", "a?".repeat(120))).unwrap();
        assert!(costly.is_match(&"x".repeat(MAX_TEXT)).is_err());
    }
}
