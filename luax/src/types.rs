//! Types and unification.
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Var(usize),
    Int,
    Float,
    Bool,
    Str,
    Unit,
    Never,
    Tuple(Vec<Ty>),
    Fn(Vec<Ty>, Box<Ty>),
    Adt(String, Vec<Ty>),
    /// A generic parameter, rigid inside its own definition.
    Param(String),
}

impl Ty {
    pub fn adt(name: &str, args: Vec<Ty>) -> Ty {
        Ty::Adt(name.to_string(), args)
    }
    pub fn is_prim(&self) -> bool {
        matches!(self, Ty::Int | Ty::Float | Ty::Bool | Ty::Str)
    }
}

#[derive(Default)]
pub struct Subst {
    vars: Vec<Option<Ty>>,
    trail: Vec<usize>,
}

impl Subst {
    pub fn fresh(&mut self) -> Ty {
        self.vars.push(None);
        Ty::Var(self.vars.len() - 1)
    }

    /// Resolve the outermost variable chain only.
    pub fn shallow(&self, t: &Ty) -> Ty {
        let mut t = t.clone();
        while let Ty::Var(v) = t {
            match &self.vars[v] {
                Some(n) => t = n.clone(),
                None => return Ty::Var(v),
            }
        }
        t
    }

    pub fn apply(&self, t: &Ty) -> Ty {
        match self.shallow(t) {
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|x| self.apply(x)).collect()),
            Ty::Fn(ps, r) => Ty::Fn(ps.iter().map(|x| self.apply(x)).collect(), Box::new(self.apply(&r))),
            Ty::Adt(n, args) => Ty::Adt(n, args.iter().map(|x| self.apply(x)).collect()),
            other => other,
        }
    }

    pub fn has_var(&self, t: &Ty) -> bool {
        match self.shallow(t) {
            Ty::Var(_) => true,
            Ty::Tuple(ts) => ts.iter().any(|x| self.has_var(x)),
            Ty::Fn(ps, r) => ps.iter().any(|x| self.has_var(x)) || self.has_var(&r),
            Ty::Adt(_, args) => args.iter().any(|x| self.has_var(x)),
            _ => false,
        }
    }

    fn occurs(&self, v: usize, t: &Ty) -> bool {
        match self.shallow(t) {
            Ty::Var(w) => v == w,
            Ty::Tuple(ts) => ts.iter().any(|x| self.occurs(v, x)),
            Ty::Fn(ps, r) => ps.iter().any(|x| self.occurs(v, x)) || self.occurs(v, &r),
            Ty::Adt(_, args) => args.iter().any(|x| self.occurs(v, x)),
            _ => false,
        }
    }

    /// Unify; on failure, bindings made so far stay (use `try_unify` to roll back).
    pub fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (a, b) = (self.shallow(a), self.shallow(b));
        match (&a, &b) {
            (Ty::Never, _) | (_, Ty::Never) => true,
            (Ty::Var(x), Ty::Var(y)) if x == y => true,
            (Ty::Var(x), t) | (t, Ty::Var(x)) => {
                if self.occurs(*x, t) {
                    return false;
                }
                self.vars[*x] = Some(t.clone());
                self.trail.push(*x);
                true
            }
            (Ty::Int, Ty::Int) | (Ty::Float, Ty::Float) | (Ty::Bool, Ty::Bool) | (Ty::Str, Ty::Str) | (Ty::Unit, Ty::Unit) => true,
            (Ty::Param(x), Ty::Param(y)) => x == y,
            (Ty::Tuple(x), Ty::Tuple(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| self.unify(p, q)),
            (Ty::Fn(p1, r1), Ty::Fn(p2, r2)) => p1.len() == p2.len() && p1.iter().zip(p2).all(|(p, q)| self.unify(p, q)) && self.unify(r1, r2),
            (Ty::Adt(n1, a1), Ty::Adt(n2, a2)) => n1 == n2 && a1.len() == a2.len() && a1.iter().zip(a2).all(|(p, q)| self.unify(p, q)),
            _ => false,
        }
    }

    pub fn try_unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let mark = self.trail.len();
        if self.unify(a, b) {
            true
        } else {
            while self.trail.len() > mark {
                let v = self.trail.pop().unwrap();
                self.vars[v] = None;
            }
            false
        }
    }

    pub fn show(&self, t: &Ty) -> String {
        let mut s = String::new();
        self.write(&mut s, t);
        s
    }

    fn write(&self, out: &mut String, t: &Ty) {
        match self.shallow(t) {
            Ty::Var(_) => out.push('_'),
            Ty::Int => out.push_str("int"),
            Ty::Float => out.push_str("float"),
            Ty::Bool => out.push_str("bool"),
            Ty::Str => out.push_str("str"),
            Ty::Unit => out.push_str("()"),
            Ty::Never => out.push('!'),
            Ty::Param(n) => out.push_str(&n),
            Ty::Tuple(ts) => {
                out.push('(');
                for (i, x) in ts.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    self.write(out, x);
                }
                if ts.len() == 1 {
                    out.push(',');
                }
                out.push(')');
            }
            Ty::Fn(ps, r) => {
                out.push_str("fn(");
                for (i, x) in ps.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    self.write(out, x);
                }
                out.push(')');
                if self.shallow(&r) != Ty::Unit {
                    out.push_str(" -> ");
                    self.write(out, &r);
                }
            }
            Ty::Adt(n, args) => {
                let _ = write!(out, "{}", n);
                if !args.is_empty() {
                    out.push('<');
                    for (i, x) in args.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        self.write(out, x);
                    }
                    out.push('>');
                }
            }
        }
    }
}

/// Replace generic parameters by the given types.
pub fn subst_params(t: &Ty, map: &std::collections::HashMap<String, Ty>) -> Ty {
    match t {
        Ty::Param(n) => map.get(n).cloned().unwrap_or_else(|| t.clone()),
        Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|x| subst_params(x, map)).collect()),
        Ty::Fn(ps, r) => Ty::Fn(ps.iter().map(|x| subst_params(x, map)).collect(), Box::new(subst_params(r, map))),
        Ty::Adt(n, args) => Ty::Adt(n.clone(), args.iter().map(|x| subst_params(x, map)).collect()),
        _ => t.clone(),
    }
}
