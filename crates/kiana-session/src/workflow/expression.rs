//! Deterministic expressions and typed input interpolation.

use std::cmp::Ordering;

use serde_json::{Map, Value};

use super::WorkflowError;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Value(Value),
    Identifier(String),
    Dot,
    Open,
    Close,
    Comma,
    Operator(Op),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Not,
}

impl Op {
    fn precedence(self) -> u8 {
        match self {
            Self::Or => 1,
            Self::And => 2,
            Self::Eq | Self::Ne | Self::Lt | Self::Le | Self::Gt | Self::Ge => 3,
            Self::Not => 4,
        }
    }
}

#[derive(Debug)]
pub(super) struct Expression(Expr);

#[derive(Debug)]
enum Expr {
    Literal(Value),
    Path(Vec<String>),
    Call(String, Vec<Expr>),
    Binary(Op, Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
}

pub(super) fn parse(source: &str) -> Result<Expression, WorkflowError> {
    let tokens = lex(source)?;
    let mut parser = Parser {
        tokens: &tokens,
        position: 0,
    };
    let result = parser.expression(1)?;
    if parser.peek().is_some() {
        return Err(error("unexpected text following an expression"));
    }
    Ok(Expression(result))
}

fn lex(mut rest: &str) -> Result<Vec<Token>, WorkflowError> {
    let mut tokens = Vec::new();
    while !rest.trim_start().is_empty() {
        if tokens.len() >= 256 {
            return Err(error("expression exceeds 256 tokens"));
        }
        rest = rest.trim_start();
        let (token, bytes) = lex_token(rest)?;
        tokens.push(token);
        rest = &rest[bytes..];
    }
    Ok(tokens)
}

fn lex_token(rest: &str) -> Result<(Token, usize), WorkflowError> {
    let operators = [
        ("||", Op::Or),
        ("&&", Op::And),
        ("==", Op::Eq),
        ("!=", Op::Ne),
        ("<=", Op::Le),
        (">=", Op::Ge),
        ("<", Op::Lt),
        (">", Op::Gt),
        ("!", Op::Not),
    ];
    if let Some((raw, op)) = operators.into_iter().find(|(raw, _)| rest.starts_with(raw)) {
        return Ok((Token::Operator(op), raw.len()));
    }
    let first = rest.as_bytes()[0];
    let symbol = match first {
        b'.' => Some(Token::Dot),
        b'(' => Some(Token::Open),
        b')' => Some(Token::Close),
        b',' => Some(Token::Comma),
        _ => None,
    };
    if let Some(symbol) = symbol {
        return Ok((symbol, 1));
    }
    if matches!(first, b'"' | b'\'') {
        return lex_string(rest, first);
    }
    if first.is_ascii_digit() || first == b'-' {
        let length = numeric_prefix(rest);
        let value = kiana_json::parse_native(&rest[..length])
            .map_err(|_| error("invalid numeric expression literal"))?;
        return Ok((Token::Value(value), length));
    }
    let len = rest
        .bytes()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        .count();
    if len == 0 {
        return Err(error("unexpected character in expression"));
    }
    let token = match &rest[..len] {
        "true" => Token::Value(Value::Bool(true)),
        "false" => Token::Value(Value::Bool(false)),
        "null" => Token::Value(Value::Null),
        name => Token::Identifier(name.to_owned()),
    };
    Ok((token, len))
}

fn numeric_prefix(source: &str) -> usize {
    let mut end = usize::from(source.starts_with('-'));
    let digits = |from| {
        source.as_bytes()[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    end += digits(end);
    if source.as_bytes().get(end) == Some(&b'.') && digits(end + 1) != 0 {
        end += 1 + digits(end + 1);
    }
    if matches!(source.as_bytes().get(end), Some(b'e' | b'E')) {
        end += 1;
        end += usize::from(matches!(source.as_bytes().get(end), Some(b'+' | b'-')));
        end += digits(end);
    }
    end
}

fn lex_string(rest: &str, quote: u8) -> Result<(Token, usize), WorkflowError> {
    let mut escaped = false;
    for (index, byte) in rest.bytes().enumerate().skip(1) {
        if escaped {
            escaped = false;
        } else if byte == b'\\' && quote == b'"' {
            escaped = true;
        } else if byte == quote {
            let len = index + 1;
            let value = if quote == b'"' {
                kiana_json::parse_native(&rest[..len])
                    .map_err(|_| error("invalid string expression literal"))?
            } else {
                Value::String(rest[1..index].to_owned())
            };
            return Ok((Token::Value(value), len));
        }
    }
    Err(error("unterminated string expression literal"))
}

struct Parser<'a> {
    tokens: &'a [Token],
    position: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    fn take(&mut self) -> Option<Token> {
        let token = self.peek()?.clone();
        self.position += 1;
        Some(token)
    }

    fn expect(&mut self, token: Token) -> Result<(), WorkflowError> {
        if self.take() == Some(token) {
            Ok(())
        } else {
            Err(error("unexpected token in expression"))
        }
    }

    fn expression(&mut self, min_precedence: u8) -> Result<Expr, WorkflowError> {
        let mut left = self.operand()?;
        while let Some(Token::Operator(op)) = self.peek() {
            let op = *op;
            if op == Op::Not || op.precedence() < min_precedence {
                break;
            }
            self.take();
            let right = self.expression(op.precedence() + 1)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn operand(&mut self) -> Result<Expr, WorkflowError> {
        match self.take() {
            Some(Token::Value(value)) => Ok(Expr::Literal(value)),
            Some(Token::Identifier(name)) if self.peek() == Some(&Token::Open) => self.call(name),
            Some(Token::Identifier(name)) => self.path(name),
            Some(Token::Operator(Op::Not)) => Ok(Expr::Not(Box::new(self.operand()?))),
            Some(Token::Open) => {
                let result = self.expression(1)?;
                self.expect(Token::Close)?;
                Ok(result)
            }
            _ => Err(error("expected an expression operand")),
        }
    }

    fn call(&mut self, name: String) -> Result<Expr, WorkflowError> {
        self.expect(Token::Open)?;
        let arity = match name.as_str() {
            "contains" => 2,
            "length" => 1,
            _ => return Err(error(format!("unknown function `{name}`"))),
        };
        let mut values = Vec::with_capacity(arity);
        for index in 0..arity {
            if index != 0 {
                self.expect(Token::Comma)?;
            }
            values.push(self.expression(1)?);
        }
        self.expect(Token::Close)?;
        Ok(Expr::Call(name, values))
    }

    fn path(&mut self, name: String) -> Result<Expr, WorkflowError> {
        let mut keys = vec![name];
        while self.peek() == Some(&Token::Dot) {
            self.take();
            let key = match self.take() {
                Some(Token::Identifier(key)) => key,
                Some(Token::Value(Value::Number(index))) if index.is_u64() => index.to_string(),
                Some(Token::Value(value @ (Value::Bool(_) | Value::Null))) => {
                    kiana_json::stringify_native(&value)
                }
                _ => return Err(error("expected field name after dot")),
            };
            keys.push(key);
        }
        Ok(Expr::Path(keys))
    }
}

impl Expression {
    pub(super) fn test(&self, context: &Map<String, Value>) -> Result<bool, WorkflowError> {
        boolean(&self.0.evaluate(context)?)
    }
}

impl Expr {
    fn evaluate(&self, context: &Map<String, Value>) -> Result<Value, WorkflowError> {
        Ok(match self {
            Self::Literal(value) => value.clone(),
            Self::Path(keys) => lookup(context, keys)?.clone(),
            Self::Not(expr) => Value::Bool(!boolean(&expr.evaluate(context)?)?),
            Self::Call(name, args) => call(name, args, context)?,
            Self::Binary(op, left, right) => {
                let left = left.evaluate(context)?;
                let comparison = match op {
                    Op::And => boolean(&left)? && boolean(&right.evaluate(context)?)?,
                    Op::Or => boolean(&left)? || boolean(&right.evaluate(context)?)?,
                    _ => compare(*op, &left, &right.evaluate(context)?)?,
                };
                Value::Bool(comparison)
            }
        })
    }
}

fn lookup<'a>(
    context: &'a Map<String, Value>,
    path: &[String],
) -> Result<&'a Value, WorkflowError> {
    let missing = || error(format!("unknown value `{}`", path.join(".")));
    let mut value = context.get(&path[0]).ok_or_else(missing)?;
    for key in &path[1..] {
        value = if value.is_array() {
            key.parse::<usize>().ok().and_then(|index| value.get(index))
        } else {
            value.get(key)
        }
        .ok_or_else(missing)?;
    }
    Ok(value)
}

fn call(name: &str, args: &[Expr], context: &Map<String, Value>) -> Result<Value, WorkflowError> {
    let input = args[0].evaluate(context)?;
    match name {
        "length" => {
            let length = match input {
                Value::Array(items) => items.len(),
                Value::Object(entries) => entries.len(),
                Value::String(text) => text.chars().count(),
                _ => return Err(error("length expects a string, array or object")),
            };
            Ok(Value::from(length))
        }
        "contains" => {
            let item = args[1].evaluate(context)?;
            let contains = match input {
                Value::Array(items) => items
                    .iter()
                    .any(|entry| kiana_json::deep_equal(entry, &item)),
                Value::String(text) => text.contains(
                    item.as_str()
                        .ok_or_else(|| error("contains expects a substring"))?,
                ),
                Value::Object(entries) => entries.contains_key(
                    item.as_str()
                        .ok_or_else(|| error("contains expects an object key"))?,
                ),
                _ => return Err(error("contains expects a string, array or object")),
            };
            Ok(Value::Bool(contains))
        }
        _ => Err(error("unknown expression function")),
    }
}

fn compare(op: Op, left: &Value, right: &Value) -> Result<bool, WorkflowError> {
    if matches!(op, Op::Eq | Op::Ne) {
        return Ok(kiana_json::deep_equal(left, right) == (op == Op::Eq));
    }
    let relation = match (left, right) {
        (Value::String(left), Value::String(right)) => Some(left.cmp(right)),
        (Value::Number(left), Value::Number(right)) => {
            if let (Some(left), Some(right)) = (left.as_i64(), right.as_i64()) {
                Some(left.cmp(&right))
            } else if let (Some(left), Some(right)) = (left.as_u64(), right.as_u64()) {
                Some(left.cmp(&right))
            } else {
                left.as_f64()
                    .zip(right.as_f64())
                    .and_then(|(left, right)| left.partial_cmp(&right))
            }
        }
        _ => None,
    }
    .ok_or_else(|| error("ordering requires two strings or two numbers"))?;
    Ok(match op {
        Op::Lt => relation == Ordering::Less,
        Op::Le => relation != Ordering::Greater,
        Op::Gt => relation == Ordering::Greater,
        Op::Ge => relation != Ordering::Less,
        _ => unreachable!("only ordered operators reach this branch"),
    })
}

fn boolean(value: &Value) -> Result<bool, WorkflowError> {
    value
        .as_bool()
        .ok_or_else(|| error("condition must evaluate to a boolean"))
}

pub(super) fn is_template(text: &str) -> bool {
    text.strip_prefix("${")
        .and_then(|rest| rest.split_once('}'))
        .is_some_and(|(_, remainder)| remainder.is_empty())
}

pub(super) fn resolve(value: &Value, context: &Map<String, Value>) -> Result<Value, WorkflowError> {
    match value {
        Value::String(text) if is_template(text) => {
            parse(&text[2..text.len() - 1])?.0.evaluate(context)
        }
        Value::String(text) => Ok(Value::String(interpolate(text, context)?)),
        Value::Object(object) => object
            .iter()
            .map(|(key, value)| Ok((key.clone(), resolve(value, context)?)))
            .collect::<Result<Map<String, Value>, _>>()
            .map(Value::Object),
        Value::Array(items) => items
            .iter()
            .map(|value| resolve(value, context))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        _ => Ok(value.clone()),
    }
}

pub(super) fn resolve_string(
    text: &str,
    context: &Map<String, Value>,
) -> Result<String, WorkflowError> {
    match resolve(&Value::String(text.to_owned()), context)? {
        Value::String(text) => Ok(text),
        _ => Err(error("expected a string value after interpolation")),
    }
}

fn interpolate(mut text: &str, context: &Map<String, Value>) -> Result<String, WorkflowError> {
    let mut result = String::new();
    while let Some((literal, rest)) = text.split_once("${") {
        let (source, remainder) = rest
            .split_once('}')
            .ok_or_else(|| error("unclosed interpolation"))?;
        result.push_str(literal);
        let value = parse(source)?.0.evaluate(context)?;
        match &value {
            Value::String(text) => result.push_str(text),
            _ => result.push_str(&kiana_json::stringify_native(&value)),
        }
        text = remainder;
    }
    result.push_str(text);
    Ok(result)
}

fn error(message: impl Into<String>) -> WorkflowError {
    WorkflowError::Expression(message.into())
}
