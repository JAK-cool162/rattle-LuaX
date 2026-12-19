//! Diagnostics with source snippets.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Span {
    pub line: u32,
    pub col: u32,
    pub len: u32,
}

#[derive(Clone, Debug)]
pub struct Diag {
    pub msg: String,
    pub span: Span,
    pub note: Option<String>,
    /// A follow-on error that is not worth reporting (its cause was already reported).
    pub silent: bool,
}

impl Diag {
    pub fn new(msg: impl Into<String>, span: Span) -> Diag {
        Diag { msg: msg.into(), span, note: None, silent: false }
    }
    pub fn note(mut self, n: impl Into<String>) -> Diag {
        self.note = Some(n.into());
        self
    }
    pub fn render(&self, file: &str, src: &str) -> String {
        let mut out = format!("error: {}\n --> {}:{}:{}\n", self.msg, file, self.span.line, self.span.col);
        if let Some(l) = src.lines().nth(self.span.line.saturating_sub(1) as usize) {
            let n = self.span.line.to_string();
            let pad = " ".repeat(n.len());
            out.push_str(&format!("{} |\n{} | {}\n{} | {}{}\n", pad, n, l, pad, " ".repeat(self.span.col.saturating_sub(1) as usize), "^".repeat(self.span.len.max(1) as usize)));
        }
        if let Some(n) = &self.note {
            out.push_str(&format!("  = note: {}\n", n));
        }
        out
    }
}
