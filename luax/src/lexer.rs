//! Tokenizer.
use crate::diag::{Diag, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String),
    /// Punctuation or operator, e.g. "+", "::", "=>".
    P(&'static str),
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

const PUNCT: &[&str] = &[
    "..=", "...", "<<=", ">>=", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "->",
    "=>", "::", "..", "(", ")", "{", "}", "[", "]", ",", ";", ":", ".", "+", "-", "*", "/", "%", "=",
    "<", ">", "!", "&", "|", "?", "#", "@",
];

pub fn lex(src: &str) -> Result<Vec<Token>, Diag> {
    let cs: Vec<char> = src.chars().collect();
    let mut i = 0;
    let (mut line, mut col) = (1u32, 1u32);
    let mut out: Vec<Token> = Vec::new();
    macro_rules! adv {
        () => {{
            if cs[i] == '\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
            i += 1;
        }};
    }
    while i < cs.len() {
        let c = cs[i];
        if c.is_whitespace() {
            adv!();
            continue;
        }
        if c == '/' && i + 1 < cs.len() && cs[i + 1] == '/' {
            while i < cs.len() && cs[i] != '\n' {
                adv!();
            }
            continue;
        }
        if c == '/' && i + 1 < cs.len() && cs[i + 1] == '*' {
            let sp = Span { line, col, len: 2 };
            let mut depth = 0;
            loop {
                if i + 1 >= cs.len() {
                    return Err(Diag::new("unterminated block comment", sp));
                }
                if cs[i] == '/' && cs[i + 1] == '*' {
                    depth += 1;
                    adv!();
                    adv!();
                } else if cs[i] == '*' && cs[i + 1] == '/' {
                    depth -= 1;
                    adv!();
                    adv!();
                    if depth == 0 {
                        break;
                    }
                } else {
                    adv!();
                }
            }
            continue;
        }
        let start = (line, col, i);
        let mk = |tok: Tok, end: usize| Token { tok, span: Span { line: start.0, col: start.1, len: (end - start.2) as u32 } };
        if c.is_ascii_alphabetic() || c == '_' {
            let mut s = String::new();
            while i < cs.len() && (cs[i].is_ascii_alphanumeric() || cs[i] == '_') {
                s.push(cs[i]);
                adv!();
            }
            out.push(mk(Tok::Ident(s), i));
            continue;
        }
        if c.is_ascii_digit() {
            let after_dot = matches!(out.last(), Some(Token { tok: Tok::P("."), .. }));
            let mut s = String::new();
            if c == '0' && i + 1 < cs.len() && (cs[i + 1] == 'x' || cs[i + 1] == 'X') && !after_dot {
                adv!();
                adv!();
                while i < cs.len() && (cs[i].is_ascii_hexdigit() || cs[i] == '_') {
                    if cs[i] != '_' {
                        s.push(cs[i]);
                    }
                    adv!();
                }
                let v = i64::from_str_radix(&s, 16).map_err(|_| Diag::new("invalid hex literal", Span { line: start.0, col: start.1, len: (i - start.2) as u32 }))?;
                out.push(mk(Tok::Int(v), i));
                continue;
            }
            let mut is_float = false;
            while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '_') {
                if cs[i] != '_' {
                    s.push(cs[i]);
                }
                adv!();
            }
            if !after_dot {
                if i + 1 < cs.len() && cs[i] == '.' && cs[i + 1].is_ascii_digit() {
                    is_float = true;
                    s.push('.');
                    adv!();
                    while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '_') {
                        if cs[i] != '_' {
                            s.push(cs[i]);
                        }
                        adv!();
                    }
                }
                if i < cs.len() && (cs[i] == 'e' || cs[i] == 'E') {
                    let mut j = i + 1;
                    if j < cs.len() && (cs[j] == '+' || cs[j] == '-') {
                        j += 1;
                    }
                    if j < cs.len() && cs[j].is_ascii_digit() {
                        is_float = true;
                        while i < j {
                            s.push(cs[i]);
                            adv!();
                        }
                        while i < cs.len() && cs[i].is_ascii_digit() {
                            s.push(cs[i]);
                            adv!();
                        }
                    }
                }
            }
            // Optional type suffix such as 10i64, 1.5f64: accepted and ignored.
            let sfx_start = i;
            while i < cs.len() && (cs[i].is_ascii_alphanumeric() || cs[i] == '_') {
                adv!();
            }
            let sfx: String = cs[sfx_start..i].iter().collect();
            if !sfx.is_empty() {
                if sfx.starts_with('f') {
                    is_float = true;
                } else if !(sfx.starts_with('i') || sfx.starts_with('u')) {
                    return Err(Diag::new(format!("invalid literal suffix `{}`", sfx), Span { line: start.0, col: start.1, len: (i - start.2) as u32 }));
                }
            }
            let sp = Span { line: start.0, col: start.1, len: (i - start.2) as u32 };
            if is_float {
                out.push(mk(Tok::Float(s.parse().map_err(|_| Diag::new("invalid float literal", sp))?), i));
            } else {
                match s.parse::<i64>() {
                    Ok(v) if v.unsigned_abs() <= (1u64 << 53) => out.push(mk(Tok::Int(v), i)),
                    Ok(_) | Err(_) => return Err(Diag::new("integer literal is too large: `int` is exact only up to 2^53 (9007199254740992)", sp)),
                }
            }
            continue;
        }
        if c == '"' {
            adv!();
            let mut s = String::new();
            loop {
                if i >= cs.len() {
                    return Err(Diag::new("unterminated string literal", Span { line: start.0, col: start.1, len: 1 }));
                }
                let d = cs[i];
                if d == '"' {
                    adv!();
                    break;
                }
                if d == '\\' {
                    adv!();
                    if i >= cs.len() {
                        continue;
                    }
                    let e = cs[i];
                    adv!();
                    match e {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        'r' => s.push('\r'),
                        '0' => s.push('\0'),
                        '\\' => s.push('\\'),
                        '"' => s.push('"'),
                        '\'' => s.push('\''),
                        '\n' => {
                            while i < cs.len() && cs[i].is_whitespace() {
                                adv!();
                            }
                        }
                        _ => return Err(Diag::new(format!("unknown escape `\\{}`", e), Span { line, col: col - 2, len: 2 })),
                    }
                    continue;
                }
                s.push(d);
                adv!();
            }
            out.push(mk(Tok::Str(s), i));
            continue;
        }
        if c == '\'' {
            // Character literal; becomes a one-character string.
            adv!();
            let ch;
            if i < cs.len() && cs[i] == '\\' {
                adv!();
                let e = cs.get(i).copied().unwrap_or(' ');
                adv!();
                ch = match e {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    '0' => '\0',
                    other => other,
                };
            } else if i < cs.len() {
                ch = cs[i];
                adv!();
            } else {
                return Err(Diag::new("unterminated character literal", Span { line: start.0, col: start.1, len: 1 }));
            }
            if i >= cs.len() || cs[i] != '\'' {
                return Err(Diag::new("lifetimes are not supported; this is not a character literal", Span { line: start.0, col: start.1, len: 2 }));
            }
            adv!();
            out.push(mk(Tok::Str(ch.to_string()), i));
            continue;
        }
        let mut matched = None;
        for p in PUNCT {
            let pc: Vec<char> = p.chars().collect();
            if i + pc.len() <= cs.len() && cs[i..i + pc.len()] == pc[..] {
                matched = Some(*p);
                break;
            }
        }
        match matched {
            Some(p) => {
                for _ in 0..p.len() {
                    adv!();
                }
                out.push(mk(Tok::P(p), i));
            }
            None => return Err(Diag::new(format!("unexpected character `{}`", c), Span { line, col, len: 1 })),
        }
    }
    out.push(Token { tok: Tok::Eof, span: Span { line, col, len: 0 } });
    Ok(out)
}
