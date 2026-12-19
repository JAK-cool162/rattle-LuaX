//! Lua-safe names.
const RESERVED: &[&str] = &[
    // Lua keywords
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in", "local", "nil", "not", "or",
    "repeat", "return", "then", "true", "until", "while", "continue",
    // globals the generated code relies on
    "print", "error", "math", "string", "table", "pairs", "ipairs", "type", "tostring", "tonumber", "select", "next",
    "setmetatable", "getmetatable", "assert", "pcall", "os", "coroutine", "buffer", "bit32", "utf8", "require", "game",
    "workspace", "script", "task", "warn", "typeof", "unpack", "rawget", "rawset", "rawequal", "_G", "_ENV",
];

pub fn mangle(name: &str) -> String {
    if RESERVED.contains(&name) || name.starts_with("lx_") || name.starts_with("__") {
        format!("{}_", name)
    } else {
        name.to_string()
    }
}

/// Edit distance, for "did you mean" hints.
pub fn similar(a: &str, candidates: impl Iterator<Item = String>) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for c in candidates {
        let d = lev(a, &c);
        if d <= (a.len() / 3 + 1) && best.as_ref().map_or(true, |(bd, _)| d < *bd) {
            best = Some((d, c));
        }
    }
    best.map(|(_, c)| c)
}

fn lev(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i];
        for j in 1..=b.len() {
            let c = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur.push((prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + c));
        }
        prev = cur;
    }
    prev[b.len()]
}
