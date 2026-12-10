//! ASCII FBX (7.x) parser. Produces the same `fbx::Node` tree that the binary reader builds,
//! so the geometry and transform extraction in `fbx.rs` is shared by both formats.
//!
//! Grammar (informal):
//! ```text
//! node  := IDENT ':' [prop (',' prop)*] ['{' node* '}']
//! prop  := STRING | NUMBER | 'T' | 'F' | 'Y' | 'N' | '*' INT '{' 'a' ':' [NUMBER (',' NUMBER)*] '}'
//! ```
//! `;` starts a comment that runs to the end of the line.

use crate::fbx::{Node, Prop};
use anyhow::{anyhow, Result};

/// Nesting limit, so a malicious file cannot overflow the stack.
const MAX_DEPTH: usize = 256;

/// Parses a whole ASCII FBX document. The returned root has the top-level nodes as children.
pub fn parse(src: &str) -> Result<Node> {
    let mut p = Parser { s: src.as_bytes(), pos: 0 };
    let children = p.nodes(0)?;
    Ok(Node { name: String::new(), props: Vec::new(), children })
}

struct Parser<'a> {
    s: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn err(&self, at: usize, msg: impl std::fmt::Display) -> anyhow::Error {
        let at = at.min(self.s.len());
        let line = self.s[..at].iter().filter(|&&c| c == b'\n').count() + 1;
        anyhow!("FBX ASCII parse error at line {line}: {msg}")
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }

    /// Skips whitespace and `;` comments.
    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c == b';' {
                while let Some(c) = self.peek() {
                    if c == b'\n' {
                        break;
                    }
                    self.pos += 1;
                }
            } else if c.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    /// Parses sibling nodes until `}` (inside braces) or end of file (at the top level).
    fn nodes(&mut self, depth: usize) -> Result<Vec<Node>> {
        if depth > MAX_DEPTH {
            return Err(self.err(self.pos, "nesting is too deep"));
        }
        let mut out = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                None if depth == 0 => return Ok(out),
                None => return Err(self.err(self.pos, "unexpected end of file, a '{' is not closed")),
                Some(b'}') if depth > 0 => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(b'}') => return Err(self.err(self.pos, "unexpected '}'")),
                Some(_) => out.push(self.node(depth)?),
            }
        }
    }

    fn node(&mut self, depth: usize) -> Result<Node> {
        let start = self.pos;
        let name = self.ident().ok_or_else(|| self.err(self.pos, "expected a node name"))?;
        self.skip_ws();
        if self.peek() != Some(b':') {
            return Err(self.err(start, format!("expected ':' after '{name}'")));
        }
        self.pos += 1;
        let mut props = Vec::new();
        self.skip_ws();
        if self.at_value() {
            loop {
                props.push(self.value()?);
                self.skip_ws();
                if self.peek() == Some(b',') {
                    self.pos += 1;
                    self.skip_ws();
                    continue;
                }
                break;
            }
        }
        self.skip_ws();
        let children = if self.peek() == Some(b'{') {
            self.pos += 1;
            self.nodes(depth + 1)?
        } else {
            Vec::new()
        };
        Ok(Node { name, props, children })
    }

    /// Node or property names: letters, digits, `_`, `-` and `.`.
    fn ident(&mut self) -> Option<String> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || c == b'.' {
                self.pos += 1;
            } else {
                break;
            }
        }
        (self.pos > start).then(|| String::from_utf8_lossy(&self.s[start..self.pos]).into_owned())
    }

    /// Whether the next token is a property value rather than the start of a new node or a brace.
    fn at_value(&self) -> bool {
        match self.peek() {
            Some(b'"' | b'*' | b'-' | b'+' | b'.') => true,
            Some(c) if c.is_ascii_digit() => true,
            Some(c) if c.is_ascii_alphabetic() => {
                // A bare word is a boolean value unless it is a node name (followed by ':').
                let mut p = self.pos;
                while p < self.s.len() && (self.s[p].is_ascii_alphanumeric() || self.s[p] == b'_') {
                    p += 1;
                }
                while p < self.s.len() && self.s[p].is_ascii_whitespace() {
                    p += 1;
                }
                self.s.get(p) != Some(&b':')
            }
            _ => false,
        }
    }

    fn value(&mut self) -> Result<Prop> {
        match self.peek() {
            Some(b'"') => self.string(),
            Some(b'*') => self.array(),
            Some(c) if c.is_ascii_alphabetic() => {
                let at = self.pos;
                let word = self.ident().unwrap_or_default();
                match word.as_str() {
                    "T" | "Y" => Ok(Prop::Bool(true)),
                    "F" | "N" => Ok(Prop::Bool(false)),
                    _ => Err(self.err(at, format!("unexpected bare word '{word}' (expected a value)"))),
                }
            }
            _ => self.number().map(|n| match n {
                Num::Int(i) => Prop::Int(i),
                Num::Float(f) => Prop::Float(f),
            }),
        }
    }

    fn string(&mut self) -> Result<Prop> {
        let start = self.pos;
        self.pos += 1;
        let body = self.pos;
        while let Some(c) = self.peek() {
            if c == b'"' {
                let text = String::from_utf8_lossy(&self.s[body..self.pos]).into_owned();
                self.pos += 1;
                return Ok(Prop::Str(text));
            }
            self.pos += 1;
        }
        Err(self.err(start, "unterminated string"))
    }

    /// `*N { a: v,v,... }`. All-integer arrays become `ArrI`, everything else `ArrF`.
    fn array(&mut self) -> Result<Prop> {
        let at = self.pos;
        self.pos += 1;
        self.skip_ws();
        let count = match self.number()? {
            Num::Int(n) if n >= 0 => n as usize,
            _ => return Err(self.err(at, "array length must be a non-negative integer")),
        };
        self.skip_ws();
        if self.peek() != Some(b'{') {
            return Err(self.err(self.pos, "expected '{' after array length"));
        }
        self.pos += 1;
        self.skip_ws();
        if self.ident().as_deref() != Some("a") {
            return Err(self.err(self.pos, "expected 'a:' at the start of an array"));
        }
        self.skip_ws();
        if self.peek() != Some(b':') {
            return Err(self.err(self.pos, "expected ':' after 'a'"));
        }
        self.pos += 1;
        let mut nums: Vec<Num> = Vec::with_capacity(count);
        self.skip_ws();
        while self.peek() != Some(b'}') {
            nums.push(self.number()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b'}') => {}
                _ => return Err(self.err(self.pos, "expected ',' or '}' in array")),
            }
        }
        self.pos += 1;
        if nums.iter().all(|n| matches!(n, Num::Int(_))) {
            Ok(Prop::ArrI(nums.into_iter().map(|n| if let Num::Int(i) = n { i } else { 0 }).collect()))
        } else {
            Ok(Prop::ArrF(
                nums.into_iter()
                    .map(|n| match n {
                        Num::Int(i) => i as f32,
                        Num::Float(f) => f as f32,
                    })
                    .collect(),
            ))
        }
    }

    fn number(&mut self) -> Result<Num> {
        let start = self.pos;
        if matches!(self.peek(), Some(b'-' | b'+')) {
            self.pos += 1;
        }
        let mut is_float = false;
        while let Some(c) = self.peek() {
            match c {
                b'0'..=b'9' => {}
                b'.' | b'e' | b'E' => is_float = true,
                b'-' | b'+' if matches!(self.s.get(self.pos - 1), Some(b'e' | b'E')) => {}
                _ => break,
            }
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.s[start..self.pos]).unwrap_or("");
        if text.is_empty() || text == "-" || text == "+" {
            return Err(self.err(start, "expected a number or a string"));
        }
        if is_float {
            text.parse::<f64>().map(Num::Float).map_err(|_| self.err(start, format!("bad number '{text}'")))
        } else {
            text.parse::<i64>().map(Num::Int).map_err(|_| self.err(start, format!("bad integer '{text}'")))
        }
    }
}

enum Num {
    Int(i64),
    Float(f64),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_nodes_props_and_arrays() {
        let src = "; comment\nA: 1, \"x y\", T, -2.5e1 {\n  B: *3 { a: 1,2,3 }\n  C: *2 {a: 0.5, 1.0}\n  D:\n}\n";
        let root = parse(src).unwrap();
        let a = root.child("A").unwrap();
        assert!(matches!(a.props[0], Prop::Int(1)));
        assert!(matches!(&a.props[1], Prop::Str(s) if s == "x y"));
        assert!(matches!(a.props[2], Prop::Bool(true)));
        assert!(matches!(a.props[3], Prop::Float(f) if f == -25.0));
        assert!(matches!(&a.child("B").unwrap().props[0], Prop::ArrI(v) if v == &[1, 2, 3]));
        assert!(matches!(&a.child("C").unwrap().props[0], Prop::ArrF(v) if v == &[0.5, 1.0]));
        assert!(a.child("D").unwrap().props.is_empty());
    }

    #[test]
    fn errors_carry_line_numbers() {
        let err = parse("A: 1 {\n  B: 2\n").unwrap_err().to_string();
        assert!(err.contains("line"), "{err}");
        let err = parse("A: 1\n}\n").unwrap_err().to_string();
        assert!(err.contains("line 2"), "{err}");
    }
}
