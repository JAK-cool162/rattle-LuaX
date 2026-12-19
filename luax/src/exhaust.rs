//! Pattern exhaustiveness (Maranget's usefulness algorithm), with witnesses.
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Ctor {
    Variant { enum_name: String, name: String, arity: usize },
    Bool(bool),
    Tuple(usize),
    Struct(String, usize),
    /// Integer / string literals and ranges: an unbounded domain.
    Lit(String),
}

#[derive(Clone, Debug)]
pub enum DPat {
    Wild,
    Ctor(Ctor, Vec<DPat>),
    Or(Vec<DPat>),
}

/// For each enum: its variants with arities, in declaration order.
pub type EnumShapes = HashMap<String, Vec<(String, usize)>>;

fn expand(rows: &[Vec<DPat>]) -> Vec<Vec<DPat>> {
    let mut out = Vec::new();
    for r in rows {
        match &r[0] {
            DPat::Or(alts) => {
                let mut sub = Vec::new();
                for a in alts {
                    let mut nr = vec![a.clone()];
                    nr.extend_from_slice(&r[1..]);
                    sub.push(nr);
                }
                out.extend(expand(&sub));
            }
            _ => out.push(r.clone()),
        }
    }
    out
}

fn specialize(rows: &[Vec<DPat>], c: &Ctor, arity: usize) -> Vec<Vec<DPat>> {
    let mut out = Vec::new();
    for r in rows {
        match &r[0] {
            DPat::Wild => {
                let mut nr = vec![DPat::Wild; arity];
                nr.extend_from_slice(&r[1..]);
                out.push(nr);
            }
            DPat::Ctor(c2, args) if c2 == c => {
                let mut nr = args.clone();
                nr.extend_from_slice(&r[1..]);
                out.push(nr);
            }
            _ => {}
        }
    }
    out
}

fn arity(c: &Ctor) -> usize {
    match c {
        Ctor::Variant { arity, .. } => *arity,
        Ctor::Tuple(n) | Ctor::Struct(_, n) => *n,
        _ => 0,
    }
}

fn render(c: &Ctor, args: &[String]) -> String {
    match c {
        Ctor::Variant { enum_name, name, arity } => {
            let prefix = if enum_name == "Option" || enum_name == "Result" { String::new() } else { format!("{}::", enum_name) };
            if *arity == 0 {
                format!("{}{}", prefix, name)
            } else {
                format!("{}{}({})", prefix, name, args.join(", "))
            }
        }
        Ctor::Bool(b) => b.to_string(),
        Ctor::Tuple(_) => format!("({})", args.join(", ")),
        Ctor::Struct(n, _) => format!("{} {{ .. }}", n),
        Ctor::Lit(_) => "_".into(),
    }
}

/// Returns a description of one value vector (length n) that no row matches.
pub fn missing(rows: &[Vec<DPat>], n: usize, enums: &EnumShapes) -> Option<Vec<String>> {
    if n == 0 {
        return if rows.is_empty() { Some(vec![]) } else { None };
    }
    let rows = expand(rows);
    let mut heads: Vec<Ctor> = Vec::new();
    for r in &rows {
        if let DPat::Ctor(c, _) = &r[0] {
            if !heads.contains(c) {
                heads.push(c.clone());
            }
        }
    }
    // The full signature of the column's type, when it is finite.
    let signature: Option<Vec<Ctor>> = heads.first().and_then(|h| match h {
        Ctor::Variant { enum_name, .. } => enums.get(enum_name).map(|vs| vs.iter().map(|(name, arity)| Ctor::Variant { enum_name: enum_name.clone(), name: name.clone(), arity: *arity }).collect()),
        Ctor::Bool(_) => Some(vec![Ctor::Bool(false), Ctor::Bool(true)]),
        Ctor::Tuple(_) | Ctor::Struct(..) => Some(vec![h.clone()]),
        Ctor::Lit(_) => None,
    });
    if let Some(sig) = &signature {
        let complete = sig.iter().all(|c| heads.contains(c));
        if complete {
            for c in sig {
                let a = arity(c);
                let spec = specialize(&rows, c, a);
                if let Some(w) = missing(&spec, a + n - 1, enums) {
                    let mut out = vec![render(c, &w[..a])];
                    out.extend_from_slice(&w[a..]);
                    return Some(out);
                }
            }
            return None;
        }
        // Some constructor never appears: it is missing if the rest isn't covered by wildcards.
        let def: Vec<Vec<DPat>> = rows.iter().filter(|r| matches!(r[0], DPat::Wild)).map(|r| r[1..].to_vec()).collect();
        let w = missing(&def, n - 1, enums)?;
        let absent = sig.iter().find(|c| !heads.contains(c)).unwrap();
        let wild_args = vec!["_".to_string(); arity(absent)];
        let mut out = vec![render(absent, &wild_args)];
        out.extend(w);
        return Some(out);
    }
    let def: Vec<Vec<DPat>> = rows.iter().filter(|r| matches!(r[0], DPat::Wild)).map(|r| r[1..].to_vec()).collect();
    let w = missing(&def, n - 1, enums)?;
    let mut out = vec!["_".to_string()];
    out.extend(w);
    Some(out)
}
