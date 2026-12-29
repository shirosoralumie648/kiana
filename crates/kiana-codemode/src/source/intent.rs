use std::collections::HashSet;
use std::iter::Peekable;
use std::str::Chars;

use super::{CodemodeSourceError, CodemodeSourceOptions, parse_codemode_source};

/// Static source intent for an approval or UI preview. Tool names are JavaScript
/// property keys in source order. Resolve them against the actual tool registry.
#[derive(Debug, Clone, PartialEq)]
pub struct CodemodeSourceIntent {
    /// 从源码 options 行解析出的选项（没有 options 行时取默认值）。
    pub options: CodemodeSourceOptions,
    /// 源码里直接点到的工具名，按首次出现的顺序，供审批和 UI 预览使用。
    pub referenced_tools: Vec<String>,
    /// Computed properties and uses of the tools object as a value need runtime resolution.
    pub uses_dynamic_tools_access: bool,
    /// 源码是否调用了 `store`，用于判断是否需要写权限。
    pub writes_store: bool,
}

/// Inspect a script without initializing the sandbox. This lexical scan recognizes
/// direct tool references, including references in template expressions. Scope and
/// execution paths are left to the JavaScript engine and runtime tool authorization.
pub fn inspect_codemode_source(input: &str) -> Result<CodemodeSourceIntent, CodemodeSourceError> {
    let parsed = parse_codemode_source(input)?;
    let mut lexer = Lexer {
        chars: parsed.code.chars().peekable(),
        tokens: Vec::new(),
        uncertain: false,
    };
    lexer.expression(0);
    let mut intent = CodemodeSourceIntent {
        options: parsed.options,
        referenced_tools: Vec::new(),
        uses_dynamic_tools_access: lexer.uncertain,
        writes_store: false,
    };
    let mut seen = HashSet::new();
    for (index, token) in lexer.tokens.iter().enumerate() {
        let Token::Word(word) = token else {
            continue;
        };
        let next = &lexer.tokens[index + 1..];
        if matches!(word.as_str(), "eval" | "Function")
            || (word == "globalThis" && matches!(next.first(), Some(Token::Mark('['))))
        {
            intent.uses_dynamic_tools_access = true;
        }
        if word == "store"
            && matches!(
                next,
                [Token::Mark('('), ..] | [Token::Optional, Token::Mark('('), ..]
            )
        {
            intent.writes_store = true;
        }
        if word != "tools" {
            continue;
        }
        let name = match next {
            [Token::Mark('.') | Token::Optional, Token::Word(name), ..] => Some(name),
            [
                Token::Mark('['),
                Token::Quoted(Some(name)),
                Token::Mark(']'),
                ..,
            ]
            | [
                Token::Optional,
                Token::Mark('['),
                Token::Quoted(Some(name)),
                Token::Mark(']'),
                ..,
            ] => Some(name),
            _ => None,
        };
        if let Some(name) = name {
            if seen.insert(name) {
                intent.referenced_tools.push(name.clone());
            }
        } else {
            intent.uses_dynamic_tools_access = true;
        }
    }
    Ok(intent)
}

enum Token {
    Word(String),
    Quoted(Option<String>),
    Mark(char),
    Optional,
}

struct Lexer<'a> {
    chars: Peekable<Chars<'a>>,
    tokens: Vec<Token>,
    uncertain: bool,
}

impl Lexer<'_> {
    /// Lex a script or an interpolated expression. Literal template chunks and
    /// regex bodies cannot contribute references.
    fn expression(&mut self, template_depth: usize) {
        let mut regex_allowed = true;
        let mut control_paren = false;
        let mut parens = Vec::new();
        let mut braces = 0usize;
        while let Some(character) = self.chars.next() {
            if character.is_whitespace() || character == '\u{feff}' {
                continue;
            }
            if character == '/' {
                match self.chars.peek() {
                    Some('/') => {
                        self.chars
                            .by_ref()
                            .take_while(|ch| !line_break(*ch))
                            .count();
                        continue;
                    }
                    Some('*') => {
                        self.chars.next();
                        self.block_comment();
                        continue;
                    }
                    _ if regex_allowed => {
                        self.regex();
                        self.tokens.push(Token::Mark('#'));
                        regex_allowed = false;
                        continue;
                    }
                    _ => {}
                }
            }
            if character == '}' && template_depth > 0 && braces == 0 {
                return;
            }
            if character == '{' {
                braces += 1;
            } else if character == '}' {
                braces = braces.saturating_sub(1);
            }
            let token = match character {
                quote @ ('\'' | '"') => Token::Quoted(self.quoted(quote)),
                '`' => {
                    self.tokens.push(Token::Mark('#'));
                    self.template(template_depth);
                    Token::Mark('#')
                }
                '?' if self.chars.next_if_eq(&'.').is_some() => Token::Optional,
                '+' | '-' if self.chars.next_if_eq(&character).is_some() => Token::Mark('#'),
                first if identifier_start(first) || first == '\\' => match self.word(first) {
                    Some(word) => Token::Word(word),
                    None => {
                        self.uncertain = true;
                        Token::Mark('#')
                    }
                },
                mark => Token::Mark(mark),
            };
            regex_allowed = match &token {
                Token::Word(word) => matches!(
                    word.as_str(),
                    "return"
                        | "throw"
                        | "case"
                        | "yield"
                        | "await"
                        | "void"
                        | "typeof"
                        | "delete"
                        | "in"
                        | "of"
                        | "instanceof"
                        | "else"
                        | "do"
                ),
                Token::Mark('(') => {
                    parens.push(control_paren);
                    true
                }
                Token::Mark(')') => parens.pop().unwrap_or(false),
                Token::Mark(mark) => "({[,;:?!+-*/%=<>|&^~".contains(*mark),
                _ => false,
            };
            control_paren = matches!(
                &token,
                Token::Word(word)
                    if matches!(word.as_str(), "if" | "while" | "for" | "with" | "switch" | "catch")
            );
            self.tokens.push(token);
        }
        self.uncertain |= template_depth > 0;
    }

    fn block_comment(&mut self) {
        let mut star = false;
        for character in self.chars.by_ref() {
            if star && character == '/' {
                return;
            }
            star = character == '*';
        }
    }

    fn regex(&mut self) {
        let mut escaped = false;
        let mut class = false;
        for character in self.chars.by_ref() {
            if line_break(character) {
                self.uncertain = true;
                return;
            }
            if escaped {
                escaped = false;
                continue;
            }
            match character {
                '\\' => escaped = true,
                '[' => class = true,
                ']' => class = false,
                '/' if !class => return,
                _ => {}
            }
        }
        self.uncertain = true;
    }

    fn template(&mut self, depth: usize) {
        const MAX_TEMPLATE_DEPTH: usize = 64;
        if depth == MAX_TEMPLATE_DEPTH {
            self.uncertain = true;
            self.chars.by_ref().count();
            return;
        }
        while let Some(character) = self.chars.next() {
            match character {
                '`' => return,
                '\\' => {
                    self.chars.next();
                }
                '$' if self.chars.next_if_eq(&'{').is_some() => {
                    self.tokens.push(Token::Mark('#'));
                    self.expression(depth + 1);
                    self.tokens.push(Token::Mark('#'));
                }
                _ => {}
            }
        }
        self.uncertain = true;
    }

    fn word(&mut self, first: char) -> Option<String> {
        let mut word = String::new();
        let mut character = first;
        loop {
            if character == '\\' {
                self.chars.next_if_eq(&'u')?;
                word.push(char::from_u32(self.unicode_escape()?)?);
            } else {
                word.push(character);
            }
            let Some(next) = self
                .chars
                .next_if(|c| identifier_continue(*c) || *c == '\\')
            else {
                return Some(word);
            };
            character = next;
        }
    }

    fn quoted(&mut self, quote: char) -> Option<String> {
        let mut units = Vec::new();
        let mut valid = true;
        while let Some(character) = self.chars.next() {
            if character == quote {
                return valid.then(|| String::from_utf16(&units).ok()).flatten();
            }
            if line_break(character) && character != '\u{2028}' && character != '\u{2029}' {
                return None;
            }
            if character != '\\' {
                push_utf16(&mut units, character);
                continue;
            }
            let escaped = self.chars.next()?;
            let value = match escaped {
                '\r' => {
                    self.chars.next_if_eq(&'\n');
                    continue;
                }
                character if line_break(character) => continue,
                'b' => Some(8),
                'f' => Some(12),
                'n' => Some(10),
                'r' => Some(13),
                't' => Some(9),
                'v' => Some(11),
                '0' if !self.chars.peek().is_some_and(char::is_ascii_digit) => Some(0),
                '0'..='9' => None,
                'x' => self.hex(2),
                'u' => self.unicode_escape(),
                character => Some(u32::from(character)),
            };
            match value {
                Some(code) if code <= u32::from(u16::MAX) => units.push(code as u16),
                Some(code) => match char::from_u32(code) {
                    Some(character) => push_utf16(&mut units, character),
                    None => valid = false,
                },
                None => valid = false,
            }
        }
        None
    }

    fn hex(&mut self, digits: usize) -> Option<u32> {
        (0..digits).try_fold(0u32, |value, _| {
            let next = self.chars.next_if(char::is_ascii_hexdigit)?;
            Some(value * 16 + next.to_digit(16)?)
        })
    }

    fn unicode_escape(&mut self) -> Option<u32> {
        if self.chars.next_if_eq(&'{').is_none() {
            return self.hex(4);
        }
        let first = self.chars.next_if(char::is_ascii_hexdigit)?;
        let mut value = first.to_digit(16)?;
        while let Some(character) = self.chars.next_if(char::is_ascii_hexdigit) {
            value = value
                .checked_mul(16)?
                .checked_add(character.to_digit(16)?)?;
        }
        self.chars.next_if_eq(&'}')?;
        Some(value)
    }
}

fn push_utf16(units: &mut Vec<u16>, character: char) {
    units.extend_from_slice(character.encode_utf16(&mut [0; 2]));
}

fn identifier_start(character: char) -> bool {
    matches!(character, '_' | '$')
        || character.is_alphabetic()
        || (!character.is_ascii() && !character.is_whitespace() && character != '\u{feff}')
}

fn identifier_continue(character: char) -> bool {
    identifier_start(character) || character.is_ascii_digit()
}

fn line_break(character: char) -> bool {
    matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}
