//! Lua / Luau code generation from the checked syntax tree.
use crate::ast::*;
use crate::check::*;
use crate::diag::{Diag, Span};
use crate::names::mangle;
use crate::types::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    Lua54,
    Luau,
}

pub struct Opts {
    pub target: Target,
    pub lib: bool,
}

#[derive(Clone)]
struct V {
    s: String,
    atom: bool,
    pure: bool,
    call: bool,
}

impl V {
    fn lit(s: impl Into<String>) -> V {
        V { s: s.into(), atom: true, pure: true, call: false }
    }
    fn atom(s: impl Into<String>) -> V {
        V { s: s.into(), atom: true, pure: false, call: false }
    }
    fn call(s: impl Into<String>) -> V {
        V { s: s.into(), atom: true, pure: false, call: true }
    }
    fn expr(s: impl Into<String>) -> V {
        V { s: s.into(), atom: false, pure: false, call: false }
    }
    fn paren(&self) -> String {
        if self.atom {
            self.s.clone()
        } else {
            format!("({})", self.s)
        }
    }
}

#[derive(Clone)]
enum Dest {
    Discard,
    Var(String),
    Return,
}

struct LoopCtx {
    id: usize,
    used_continue: bool,
}

struct Fc {
    lines: Vec<String>,
    ind: usize,
    mut_vars: HashSet<String>,
    loops: Vec<LoopCtx>,
}

impl Fc {
    fn new(ind: usize) -> Fc {
        Fc { lines: vec![], ind, mut_vars: HashSet::new(), loops: vec![] }
    }
    fn emit(&mut self, s: impl AsRef<str>) {
        let pad = "  ".repeat(self.ind);
        for (i, l) in s.as_ref().split('\n').enumerate() {
            // A statement starting with `(` would be read as a call of the previous one.
            let guard = if i == 0 && l.starts_with('(') { ";" } else { "" };
            self.lines.push(format!("{}{}{}", pad, guard, l));
        }
    }
}

enum Lv {
    Name(String),
    Field(String, String),
    Tuple(String, usize),
    Vec(String, String),
}

impl Lv {
    fn get(&self) -> String {
        match self {
            Lv::Name(n) => n.clone(),
            Lv::Field(b, f) => format!("{}.{}", b, f),
            Lv::Tuple(b, i) => format!("{}[{}]", b, i + 1),
            Lv::Vec(b, i) => format!("lx_index({}, {})", b, i),
        }
    }
    fn set(&self, v: &str) -> String {
        match self {
            Lv::Name(n) => format!("{} = {}", n, v),
            Lv::Field(b, f) => format!("{}.{} = {}", b, f, v),
            Lv::Tuple(b, i) => format!("{}[{}] = {}", b, i + 1, v),
            Lv::Vec(b, i) => format!("lx_set({}, {}, {})", b, i, v),
        }
    }
}

struct RtSection {
    name: String,
    deps: Vec<String>,
    code: String,
}

pub struct Codegen<'a> {
    ck: &'a Checker,
    info: &'a Info,
    opts: Opts,
    rt: Vec<RtSection>,
    used_rt: BTreeSet<String>,
    by_lua: HashMap<String, FnSig>,
    queue: VecDeque<String>,
    queued: HashSet<String>,
    fn_code: Vec<(String, String)>,
    unit_variants: BTreeMap<String, String>,
    dbg_names: HashMap<String, String>,
    dbg_defs: Vec<(String, String)>,
    tmp: usize,
    errors: Vec<Diag>,
}

fn lua_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 32 => o.push_str(&format!("\\{:03}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn parse_runtime(src: &str) -> Vec<RtSection> {
    let mut out: Vec<RtSection> = Vec::new();
    for line in src.lines() {
        if let Some(h) = line.strip_prefix("-- @") {
            let (name, deps) = match h.split_once(':') {
                Some((n, d)) => (n.trim().to_string(), d.split_whitespace().map(String::from).collect()),
                None => (h.trim().to_string(), vec![]),
            };
            out.push(RtSection { name, deps, code: String::new() });
        } else if let Some(cur) = out.last_mut() {
            cur.code.push_str(line);
            cur.code.push('\n');
        }
    }
    for s in &mut out {
        s.code = s.code.trim_end().to_string();
    }
    out
}

/// True if `s` can be used as an operand without parentheses: no top-level
/// operator or space, and it doesn't start with `(`.
fn template_is_atomic(s: &str) -> bool {
    if s.starts_with('(') || s.is_empty() {
        return false;
    }
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    for c in s.chars() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ' ' | '+' | '-' | '*' | '/' | '%' | '<' | '>' | '=' | '~' | '#' | '^' if depth == 0 => return false,
            _ => {}
        }
    }
    true
}

fn range_parts<'e>(e: &'e Expr) -> Option<(&'e Expr, &'e Expr, bool)> {
    if let ExprKind::Range(Some(a), Some(b), incl) = &e.kind {
        Some((a, b, *incl))
    } else {
        None
    }
}

fn field_name(n: &str) -> String {
    mangle(n)
}

impl<'a> Codegen<'a> {
    pub fn new(ck: &'a Checker, opts: Opts) -> Codegen<'a> {
        let mut by_lua = HashMap::new();
        for s in ck.fns.values() {
            by_lua.insert(s.lua.clone(), s.clone());
        }
        for l in ck.methods.values() {
            for s in l {
                by_lua.insert(s.lua.clone(), s.clone());
            }
        }
        Codegen {
            ck,
            info: &ck.info,
            opts,
            rt: parse_runtime(include_str!("runtime.lua")),
            used_rt: BTreeSet::new(),
            by_lua,
            queue: VecDeque::new(),
            queued: HashSet::new(),
            fn_code: vec![],
            unit_variants: BTreeMap::new(),
            dbg_names: HashMap::new(),
            dbg_defs: vec![],
            tmp: 0,
            errors: vec![],
        }
    }

    fn new_tmp(&mut self) -> String {
        self.tmp += 1;
        format!("lx_t{}", self.tmp)
    }

    fn need(&mut self, name: &str) {
        self.used_rt.insert(name.to_string());
    }

    fn use_fn(&mut self, lua: &str) {
        let Some(sig) = self.by_lua.get(lua).cloned() else { return };
        if sig.is_extern {
            if sig.src == 1 {
                self.need(lua);
            }
            return;
        }
        if self.queued.insert(lua.to_string()) {
            self.queue.push_back(lua.to_string());
        }
    }

    fn ty(&self, e: &Expr) -> Ty {
        self.info.expr_ty[e.id].clone()
    }

    // ------------------------------------------------------------ program

    pub fn generate(mut self, user: &Program) -> Result<String, Vec<Diag>> {
        // Roots.
        let mut exports: Vec<(Option<String>, String, String)> = vec![]; // (type, name, lua)
        if self.opts.lib {
            for it in &user.items {
                match it {
                    Item::Fn(f) if f.is_pub && f.body.is_some() => {
                        let lua = mangle(&f.name);
                        self.use_fn(&lua);
                        exports.push((None, f.name.clone(), lua));
                    }
                    Item::Impl(im) => {
                        let head = match &im.self_ty {
                            TypeExpr::Path(n, _, _) => n.clone(),
                            _ => continue,
                        };
                        for f in im.fns.iter().filter(|f| f.is_pub && f.body.is_some()) {
                            let lua = self.ck.methods.get(&(head.clone(), f.name.clone())).and_then(|l| l.iter().find(|s| s.decl.span == f.span)).map(|s| s.lua.clone());
                            if let Some(lua) = lua {
                                self.use_fn(&lua);
                                exports.push((Some(head.clone()), f.name.clone(), lua));
                            }
                        }
                    }
                    _ => {}
                }
            }
        } else {
            if !self.ck.fns.contains_key("main") {
                return Err(vec![Diag::new("no `main` function found", Span { line: 1, col: 1, len: 1 }).note("define `fn main() { .. }`, or compile with `--lib` to export `pub fn`s")]);
            }
            self.use_fn("main");
        }
        // Emit every reachable function.
        while let Some(lua) = self.queue.pop_front() {
            let sig = self.by_lua[&lua].clone();
            let code = self.gen_fn(&sig);
            self.fn_code.push((lua, code));
        }
        // Constants (user ones, in order).
        let mut const_code: Vec<(String, String)> = vec![];
        for it in &user.items {
            if let Item::Const(c) = it {
                let lua = self.ck.consts[&c.name].1.clone();
                let mut f = Fc::new(0);
                let v = self.expr(&mut f, &c.value);
                f.emit(format!("{} = {}", lua, v.s));
                const_code.push((lua, f.lines.join("\n")));
            }
        }
        if !self.errors.is_empty() {
            return Err(self.errors);
        }
        // Resolve runtime dependencies.
        let mut want: BTreeSet<String> = self.used_rt.clone();
        loop {
            let mut grew = false;
            for s in &self.rt {
                if want.contains(&s.name) {
                    for d in &s.deps {
                        if want.insert(d.clone()) {
                            grew = true;
                        }
                    }
                }
            }
            if !grew {
                break;
            }
        }
        for w in &want {
            if !self.rt.iter().any(|s| &s.name == w) {
                return Err(vec![Diag::new(format!("internal error: the runtime has no `{}`", w), Span { line: 1, col: 1, len: 1 })]);
            }
        }
        let mut out = String::new();
        out.push_str("-- Generated by luax. Do not edit.\n");
        let mut nlocals = 0;
        for (name, tag) in &self.unit_variants {
            out.push_str(&format!("local {} = {{tag = {}}}\n", name, lua_str(tag)));
        }
        for s in &self.rt {
            if want.contains(&s.name) {
                out.push_str(&s.code);
                out.push('\n');
                nlocals += 1;
            }
        }
        let mut decls: Vec<String> = self.fn_code.iter().map(|(l, _)| l.clone()).collect();
        decls.extend(const_code.iter().map(|(l, _)| l.clone()));
        decls.extend(self.dbg_defs.iter().map(|(n, _)| n.clone()));
        nlocals += decls.len() + self.unit_variants.len();
        if nlocals > 190 {
            return Err(vec![Diag::new(format!("too many top-level definitions ({}); Lua allows 200 locals per chunk", nlocals), Span { line: 1, col: 1, len: 1 }).note("split the program or remove unused code")]);
        }
        for chunk in decls.chunks(40) {
            out.push_str(&format!("local {}\n", chunk.join(", ")));
        }
        for (n, code) in &self.dbg_defs {
            out.push_str(&format!("{} = {}\n", n, code));
        }
        for (_, code) in &self.fn_code {
            out.push_str(code);
            out.push('\n');
        }
        for (_, code) in &const_code {
            out.push_str(code);
            out.push('\n');
        }
        if self.opts.lib {
            out.push_str("return {\n");
            for (ty, name, lua) in exports.iter().filter(|e| e.0.is_none()) {
                let _ = ty;
                out.push_str(&format!("  {} = {},\n", field_name(name), lua));
            }
            let mut types: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
            for (ty, name, lua) in &exports {
                if let Some(t) = ty {
                    types.entry(t.clone()).or_default().push((name.clone(), lua.clone()));
                }
            }
            for (t, ms) in types {
                out.push_str(&format!("  {} = {{\n", t));
                for (n, l) in ms {
                    out.push_str(&format!("    {} = {},\n", field_name(&n), l));
                }
                out.push_str("  },\n");
            }
            out.push_str("}\n");
        } else {
            out.push_str("main()\n");
        }
        Ok(out)
    }

    fn gen_fn(&mut self, sig: &FnSig) -> String {
        let f = &*sig.decl;
        let mut fc = Fc::new(1);
        let mut params: Vec<String> = vec![];
        if let Some((kind, mut_self)) = f.self_param {
            params.push("self".into());
            if kind == SelfKind::RefMut || mut_self {
                fc.mut_vars.insert("self".into());
            }
        }
        for p in &f.params {
            params.push(mangle(&p.name));
            if p.mutable || matches!(p.ty, TypeExpr::Ref(true, ..)) {
                fc.mut_vars.insert(mangle(&p.name));
            }
        }
        let body = f.body.as_ref().unwrap();
        self.block_to(&mut fc, body, &Dest::Return);
        format!("function {}({})\n{}\nend", sig.lua, params.join(", "), fc.lines.join("\n"))
    }

    // ------------------------------------------------------------ helpers

    fn capture<R>(&mut self, f: &mut Fc, nested: bool, g: impl FnOnce(&mut Self, &mut Fc) -> R) -> (Vec<String>, R) {
        let mark = f.lines.len();
        if nested {
            f.ind += 1;
        }
        let r = g(self, f);
        if nested {
            f.ind -= 1;
        }
        (f.lines.split_off(mark), r)
    }

    fn finish(&mut self, f: &mut Fc, v: V, dest: &Dest) {
        match dest {
            Dest::Discard => {
                if v.call {
                    f.emit(v.s);
                } else if !v.pure {
                    f.emit(format!("local _ = {}", v.s));
                }
            }
            Dest::Var(n) => f.emit(format!("{} = {}", n, v.s)),
            Dest::Return => f.emit(format!("return {}", v.s)),
        }
    }

    fn exprs(&mut self, f: &mut Fc, es: &[&Expr]) -> Vec<V> {
        let mut out: Vec<V> = vec![];
        for e in es {
            let mark = f.lines.len();
            let v = self.expr(f, e);
            if f.lines.len() > mark {
                let mut spills = vec![];
                for pv in out.iter_mut() {
                    if !pv.pure {
                        let t = self.new_tmp();
                        spills.push(format!("{}local {} = {}", "  ".repeat(f.ind), t, pv.s));
                        *pv = V { s: t, atom: true, pure: true, call: false };
                    }
                }
                f.lines.splice(mark..mark, spills);
            }
            out.push(v);
        }
        out
    }

    fn spill(&mut self, f: &mut Fc, v: V) -> V {
        if v.atom && v.pure {
            return v;
        }
        let t = self.new_tmp();
        f.emit(format!("local {} = {}", t, v.s));
        V { s: t, atom: true, pure: true, call: false }
    }

    fn is_unit(&self, e: &Expr) -> bool {
        matches!(self.info.expr_ty[e.id], Ty::Unit | Ty::Never)
    }

    // ------------------------------------------------------------ blocks

    fn block_to(&mut self, f: &mut Fc, b: &Block, dest: &Dest) {
        for s in &b.stmts {
            self.stmt(f, s);
        }
        if let Some(t) = &b.tail {
            self.to_dest(f, t, dest);
        }
    }

    fn stmt(&mut self, f: &mut Fc, s: &Stmt) {
        match s {
            Stmt::Expr(e) => self.to_dest(f, e, &Dest::Discard),
            Stmt::Let { pat, init, .. } => {
                let init = init.as_ref().unwrap();
                match &pat.kind {
                    PatKind::Bind(name, m) if !matches!(self.info.pat_res.get(&pat.id), Some(PatRes::Variant { .. })) => {
                        let v = self.expr(f, init);
                        let n = mangle(name);
                        if *m || matches!(init.kind, ExprKind::Ref(true, _)) {
                            f.mut_vars.insert(n.clone());
                        }
                        if self.is_unit(init) {
                            f.emit(format!("local {}", n));
                            if v.call {
                                // evaluated above for effect
                            }
                        } else {
                            f.emit(format!("local {} = {}", n, v.s));
                        }
                    }
                    PatKind::Wild => self.to_dest(f, init, &Dest::Discard),
                    _ => {
                        let v = self.expr(f, init);
                        let v = self.spill(f, v);
                        self.bind_pat(f, pat, &v.s);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ patterns

    fn bind_pat(&mut self, f: &mut Fc, p: &Pat, src: &str) {
        match &p.kind {
            PatKind::Wild | PatKind::Int(_) | PatKind::Str(_) | PatKind::Bool(_) | PatKind::Range(..) | PatKind::Or(_) => {}
            PatKind::Bind(name, m) => {
                if matches!(self.info.pat_res.get(&p.id), Some(PatRes::Variant { .. })) {
                    return;
                }
                let n = mangle(name);
                if *m {
                    f.mut_vars.insert(n.clone());
                }
                f.emit(format!("local {} = {}", n, src));
            }
            PatKind::Tuple(ps) => {
                for (i, sp) in ps.iter().enumerate() {
                    self.bind_pat(f, sp, &format!("{}[{}]", src, i + 1));
                }
            }
            PatKind::Variant(_, ps) => {
                for (i, sp) in ps.iter().enumerate() {
                    self.bind_pat(f, sp, &format!("{}[{}]", src, i + 1));
                }
            }
            PatKind::Struct(_, fs) => {
                for (n, sp) in fs {
                    self.bind_pat(f, sp, &format!("{}.{}", src, field_name(n)));
                }
            }
        }
    }

    fn pat_conds(&mut self, p: &Pat, src: &str, out: &mut Vec<String>) {
        match &p.kind {
            PatKind::Wild => {}
            PatKind::Bind(..) => {
                if let Some(PatRes::Variant { variant, .. }) = self.info.pat_res.get(&p.id) {
                    out.push(format!("{}.tag == {}", src, lua_str(variant)));
                }
            }
            PatKind::Int(n) => out.push(format!("{} == {}", src, n)),
            PatKind::Str(s) => out.push(format!("{} == {}", src, lua_str(s))),
            PatKind::Bool(b) => out.push(if *b { src.to_string() } else { format!("not {}", src) }),
            PatKind::Range(a, b, incl) => out.push(format!("({} >= {} and {} {} {})", src, a, src, if *incl { "<=" } else { "<" }, b)),
            PatKind::Tuple(ps) => {
                for (i, sp) in ps.iter().enumerate() {
                    self.pat_conds(sp, &format!("{}[{}]", src, i + 1), out);
                }
            }
            PatKind::Variant(_, ps) => {
                if let Some(PatRes::Variant { variant, .. }) = self.info.pat_res.get(&p.id) {
                    out.push(format!("{}.tag == {}", src, lua_str(variant)));
                }
                for (i, sp) in ps.iter().enumerate() {
                    self.pat_conds(sp, &format!("{}[{}]", src, i + 1), out);
                }
            }
            PatKind::Struct(_, fs) => {
                if let Some(PatRes::Variant { variant, .. }) = self.info.pat_res.get(&p.id) {
                    out.push(format!("{}.tag == {}", src, lua_str(variant)));
                }
                for (n, sp) in fs {
                    self.pat_conds(sp, &format!("{}.{}", src, field_name(n)), out);
                }
            }
            PatKind::Or(alts) => {
                let mut parts = vec![];
                for a in alts {
                    let mut c = vec![];
                    self.pat_conds(a, src, &mut c);
                    parts.push(if c.is_empty() { "true".to_string() } else { c.join(" and ") });
                }
                out.push(format!("({})", parts.join(" or ")));
            }
        }
    }

    // ------------------------------------------------------------ expressions to a destination

    fn to_dest(&mut self, f: &mut Fc, e: &Expr, dest: &Dest) {
        let unit = self.is_unit(e);
        let dest = if unit { Dest::Discard } else { dest.clone() };
        match &e.kind {
            ExprKind::If(c, then, els) => self.gen_if(f, c, then, els.as_deref(), &dest, false),
            ExprKind::Match(scrut, arms) => self.gen_match(f, scrut, arms, &dest),
            ExprKind::Block(b) => {
                let needs_scope = b.stmts.iter().any(|s| matches!(s, Stmt::Let { .. }));
                if needs_scope && !matches!(dest, Dest::Return) {
                    f.emit("do");
                    f.ind += 1;
                    self.block_to(f, b, &dest);
                    f.ind -= 1;
                    f.emit("end");
                } else {
                    self.block_to(f, b, &dest);
                }
            }
            ExprKind::While(c, body) => {
                let (pre, cv) = self.capture(f, true, |s, f| s.expr(f, c));
                if pre.is_empty() {
                    f.emit(format!("while {} do", cv.s));
                    self.loop_body(f, |s, f| s.block_to(f, body, &Dest::Discard));
                } else {
                    f.emit("while true do");
                    f.ind += 1;
                    for l in pre {
                        f.lines.push(l);
                    }
                    f.emit(format!("if not {} then break end", cv.paren()));
                    f.ind -= 1;
                    self.loop_body(f, |s, f| s.block_to(f, body, &Dest::Discard));
                }
                f.emit("end");
                // `loop_body` emitted the body and label; close above.
            }
            ExprKind::Loop(body) => {
                f.emit("while true do");
                self.loop_body(f, |s, f| s.block_to(f, body, &Dest::Discard));
                f.emit("end");
            }
            ExprKind::For(pat, iter, body) => self.gen_for(f, pat, iter, body),
            ExprKind::Break => f.emit("do break end"),
            ExprKind::Continue => {
                if self.opts.target == Target::Luau {
                    f.emit("do continue end");
                } else {
                    let id = f.loops.last().map(|l| l.id).unwrap_or(0);
                    if let Some(l) = f.loops.last_mut() {
                        l.used_continue = true;
                    }
                    f.emit(format!("goto lx_cont_{}", id));
                }
            }
            ExprKind::Return(v) => {
                match v {
                    Some(x) if !self.is_unit(x) => {
                        let vv = self.expr(f, x);
                        if matches!(dest, Dest::Return) {
                            f.emit(format!("return {}", vv.s));
                        } else {
                            f.emit(format!("do return {} end", vv.s));
                        }
                    }
                    Some(x) => {
                        self.to_dest(f, x, &Dest::Discard);
                        f.emit("do return end");
                    }
                    None => f.emit("do return end"),
                }
            }
            ExprKind::Assign(l, r) => {
                let rv = self.expr(f, r);
                let rv = if rv.pure || rv.atom { rv } else { rv };
                let lv = self.lvalue(f, l);
                f.emit(lv.set(&rv.s));
            }
            ExprKind::CompoundAssign(op, l, r) => {
                let rv = self.expr(f, r);
                let rv = if rv.pure || matches!(l.kind, ExprKind::Ident(_)) { rv } else { self.spill(f, rv) };
                let lv = self.lvalue(f, l);
                let ty = self.ty(l);
                let cur = V::atom(lv.get());
                let nv = self.binop(*op, &ty, &cur, &rv);
                f.emit(lv.set(&nv.s));
            }
            ExprKind::MethodCall(recv, _, args) if matches!(self.info.res.get(&e.id), Some(Res::Method { assign: true, .. })) => {
                let Some(Res::Method { lua, .. }) = self.info.res.get(&e.id).cloned() else { unreachable!() };
                self.use_fn(&lua);
                let lv = self.lvalue(f, recv);
                let mut es: Vec<&Expr> = vec![];
                es.extend(args.iter());
                let vs = self.exprs(f, &es);
                let mut a = vec![lv.get()];
                a.extend(vs.into_iter().map(|v| v.s));
                f.emit(lv.set(&format!("{}({})", lua, a.join(", "))));
            }
            _ => {
                let v = self.expr(f, e);
                if unit && !matches!(dest, Dest::Discard) {
                    self.finish(f, v, &Dest::Discard);
                } else {
                    self.finish(f, v, &dest);
                }
            }
        }
    }

    fn loop_body(&mut self, f: &mut Fc, body: impl FnOnce(&mut Self, &mut Fc)) {
        self.tmp += 1;
        let id = self.tmp;
        f.loops.push(LoopCtx { id, used_continue: false });
        let (lines, _) = self.capture(f, true, |s, f| body(s, f));
        let ctx = f.loops.pop().unwrap();
        if self.opts.target == Target::Lua54 && ctx.used_continue {
            f.emit("  do");
            for l in lines {
                f.lines.push(format!("  {}", l));
            }
            f.emit("  end");
            f.emit(format!("  ::lx_cont_{}::", ctx.id));
        } else {
            f.lines.extend(lines);
        }
    }

    fn gen_if(&mut self, f: &mut Fc, c: &Expr, then: &Block, els: Option<&Expr>, dest: &Dest, elseif: bool) {
        let cv = self.expr(f, c);
        f.emit(format!("{} {} then", if elseif { "elseif" } else { "if" }, cv.s));
        f.ind += 1;
        self.block_to(f, then, dest);
        f.ind -= 1;
        match els {
            None => {}
            Some(el) => {
                if let ExprKind::If(c2, t2, e2) = &el.kind {
                    // Chain as `elseif` when the condition needs no preliminary statements.
                    let (pre, _) = self.capture(f, false, |s, f| s.expr(f, c2));
                    if pre.is_empty() {
                        self.gen_if(f, c2, t2, e2.as_deref(), dest, true);
                        if !elseif {
                            f.emit("end");
                        }
                        return;
                    }
                }
                f.emit("else");
                f.ind += 1;
                self.to_dest(f, el, dest);
                f.ind -= 1;
            }
        }
        if !elseif {
            f.emit("end");
        } else {
            // the outermost call emits `end`; nested elseif calls return into it
        }
    }

    fn gen_match(&mut self, f: &mut Fc, scrut: &Expr, arms: &[Arm], dest: &Dest) {
        let sv = self.expr(f, scrut);
        let sv = self.spill(f, sv);
        let s = sv.s.clone();
        let has_guard = arms.iter().any(|a| a.guard.is_some());
        if has_guard {
            let m = self.new_tmp();
            f.emit(format!("local {} = false", m));
            for arm in arms {
                let mut conds = vec![format!("not {}", m)];
                self.pat_conds(&arm.pat, &s, &mut conds);
                f.emit(format!("if {} then", conds.join(" and ")));
                f.ind += 1;
                self.bind_pat(f, &arm.pat, &s);
                if let Some(g) = &arm.guard {
                    let gv = self.expr(f, g);
                    f.emit(format!("if {} then", gv.s));
                    f.ind += 1;
                }
                f.emit(format!("{} = true", m));
                self.to_dest(f, &arm.body, dest);
                if arm.guard.is_some() {
                    f.ind -= 1;
                    f.emit("end");
                }
                f.ind -= 1;
                f.emit("end");
            }
            return;
        }
        // if / elseif chain; the last arm is the `else` because the match is exhaustive.
        let n = arms.len();
        let mut opened = false;
        for (i, arm) in arms.iter().enumerate() {
            let mut conds = vec![];
            self.pat_conds(&arm.pat, &s, &mut conds);
            let last = i + 1 == n;
            if conds.is_empty() || last {
                if opened {
                    f.emit("else");
                } else {
                    f.emit("do");
                }
                f.ind += 1;
                self.bind_pat(f, &arm.pat, &s);
                self.to_dest(f, &arm.body, dest);
                f.ind -= 1;
                f.emit("end");
                return;
            }
            f.emit(format!("{} {} then", if opened { "elseif" } else { "if" }, conds.join(" and ")));
            opened = true;
            f.ind += 1;
            self.bind_pat(f, &arm.pat, &s);
            self.to_dest(f, &arm.body, dest);
            f.ind -= 1;
        }
        if opened {
            f.emit("end");
        }
    }

    fn gen_for(&mut self, f: &mut Fc, pat: &Pat, iter: &Expr, body: &Block) {
        let simple = |p: &Pat| -> Option<String> {
            match &p.kind {
                PatKind::Bind(n, _) => Some(mangle(n)),
                PatKind::Wild => Some("_".into()),
                _ => None,
            }
        };
        // Numeric ranges.
        let hi_minus_one = |s: &mut Self, v: &V, incl: bool| -> String {
            let _ = s;
            if incl {
                v.s.clone()
            } else if let Ok(n) = v.s.parse::<i64>() {
                (n - 1).to_string()
            } else {
                format!("{} - 1", v.paren())
            }
        };
        if let Some(var) = simple(pat) {
            let mut head: Option<String> = None;
            if let Some((a, b, incl)) = range_parts(iter) {
                let vs = self.exprs(f, &[a, b]);
                head = Some(format!("for {} = {}, {} do", var, vs[0].s, hi_minus_one(self, &vs[1], incl)));
            } else if let ExprKind::MethodCall(r, m, margs) = &iter.kind {
                if let Some((a, b, incl)) = range_parts(r) {
                    if m == "rev" && margs.is_empty() {
                        let vs = self.exprs(f, &[a, b]);
                        head = Some(format!("for {} = {}, {}, -1 do", var, hi_minus_one(self, &vs[1], incl), vs[0].s));
                    } else if m == "step_by" && margs.len() == 1 {
                        let vs = self.exprs(f, &[a, b, &margs[0]]);
                        self.need("lx_step");
                        head = Some(format!("for {} = {}, {}, lx_step({}) do", var, vs[0].s, hi_minus_one(self, &vs[1], incl), vs[2].s));
                    }
                }
            }
            if let Some(h) = head {
                f.emit(h);
                self.loop_body(f, |s, f| s.block_to(f, body, &Dest::Discard));
                f.emit("end");
                return;
            }
        }
        let ity = self.ty(iter);
        match &ity {
            Ty::Adt(n, _) if n == "Vec" || n == "Range" => {
                let (src_expr, enumerated) = match &iter.kind {
                    ExprKind::MethodCall(r, m, a) if m == "enumerate" && a.is_empty() && matches!(self.info.expr_ty[r.id], Ty::Adt(ref n, _) if n == "Vec") => {
                        let ok = matches!(&pat.kind, PatKind::Tuple(ps) if ps.len() == 2 && ps.iter().all(|p| simple(p).is_some()));
                        if ok {
                            (&**r, true)
                        } else {
                            (iter, false)
                        }
                    }
                    _ => (iter, false),
                };
                let v = self.expr(f, src_expr);
                let v = self.spill(f, v);
                let idx = self.new_tmp();
                // A Range value used as an iterable: iterate lo..hi-1.
                if n == "Range" && !enumerated {
                    f.emit(format!("for {} = {}.lo, {}.hi - 1 do", idx, v.s, v.s));
                    let var = simple(pat).unwrap_or_else(|| idx.clone());
                    self.loop_body(f, |s, f| {
                        if var != idx {
                            f.emit(format!("local {} = {}", var, idx));
                        }
                        s.block_to(f, body, &Dest::Discard);
                    });
                    f.emit("end");
                    return;
                }
                f.emit(format!("for {} = 1, {}.n do", idx, v.s));
                let elem = format!("{}[{}]", v.s, idx);
                self.loop_body(f, |s, f| {
                    if enumerated {
                        if let PatKind::Tuple(ps) = &pat.kind {
                            if let Some(a) = simple(&ps[0]) {
                                if a != "_" {
                                    f.emit(format!("local {} = {} - 1", a, idx));
                                }
                            }
                            if let Some(b) = simple(&ps[1]) {
                                if b != "_" {
                                    f.emit(format!("local {} = {}", b, elem));
                                }
                            }
                            for p in ps {
                                if let PatKind::Bind(n, true) = &p.kind {
                                    f.mut_vars.insert(mangle(n));
                                }
                            }
                        }
                    } else {
                        s.bind_pat(f, pat, &elem);
                    }
                    s.block_to(f, body, &Dest::Discard);
                });
                f.emit("end");
            }
            Ty::Adt(n, _) if n == "HashMap" => {
                let v = self.expr(f, iter);
                let v = self.spill(f, v);
                let (k, val) = (self.new_tmp(), self.new_tmp());
                f.emit(format!("for {}, {} in pairs({}.d) do", k, val, v.s));
                self.loop_body(f, |s, f| {
                    let pair = format!("{{{}, {}}}", k, val);
                    if let PatKind::Tuple(ps) = &pat.kind {
                        for (p, src) in ps.iter().zip([&k, &val]) {
                            s.bind_pat(f, p, src);
                        }
                    } else {
                        let t = s.new_tmp();
                        f.emit(format!("local {} = {}", t, pair));
                        s.bind_pat(f, pat, &t);
                    }
                    s.block_to(f, body, &Dest::Discard);
                });
                f.emit("end");
            }
            _ => self.errors.push(Diag::new("internal error: unsupported `for` iterable", iter.span)),
        }
    }

    // ------------------------------------------------------------ lvalues

    fn lvalue(&mut self, f: &mut Fc, e: &Expr) -> Lv {
        match &e.kind {
            ExprKind::Ident(n) => Lv::Name(mangle(n)),
            ExprKind::Field(b, n) => {
                let bv = self.expr(f, b);
                let bv = if bv.atom && !bv.call { bv } else { self.spill(f, bv) };
                Lv::Field(bv.paren(), field_name(n))
            }
            ExprKind::TupleField(b, i) => {
                let bv = self.expr(f, b);
                let bv = if bv.atom && !bv.call { bv } else { self.spill(f, bv) };
                Lv::Tuple(bv.paren(), *i)
            }
            ExprKind::Index(b, i) => {
                let vs = self.exprs(f, &[b, i]);
                let (bv, iv) = (self.spill(f, vs[0].clone()), self.spill(f, vs[1].clone()));
                self.need("lx_index");
                self.need("lx_set");
                Lv::Vec(bv.s, iv.s)
            }
            ExprKind::Unary(UnOp::Deref, x) | ExprKind::Ref(_, x) => self.lvalue(f, x),
            _ => {
                self.errors.push(Diag::new("internal error: unsupported assignment target", e.span));
                Lv::Name("_".into())
            }
        }
    }

    // ------------------------------------------------------------ expressions

    fn binop(&mut self, op: BinOp, ty: &Ty, a: &V, b: &V) -> V {
        let (x, y) = (a.paren(), b.paren());
        let is_int = *ty == Ty::Int;
        let is_str = *ty == Ty::Str;
        match op {
            BinOp::Add if is_str => V::expr(format!("{} .. {}", x, y)),
            BinOp::Add => V::expr(format!("{} + {}", x, y)),
            BinOp::Sub => V::expr(format!("{} - {}", x, y)),
            BinOp::Mul => V::expr(format!("{} * {}", x, y)),
            BinOp::Div if is_int => {
                self.need("lx_idiv");
                V::call(format!("lx_idiv({}, {})", a.s, b.s))
            }
            BinOp::Div => V::expr(format!("{} / {}", x, y)),
            BinOp::Rem if is_int => {
                self.need("lx_imod");
                V::call(format!("lx_imod({}, {})", a.s, b.s))
            }
            BinOp::Rem => V::call(format!("math.fmod({}, {})", a.s, b.s)),
            BinOp::Eq | BinOp::Ne => {
                let neg = op == BinOp::Ne;
                if ty.is_prim() || *ty == Ty::Unit {
                    V::expr(format!("{} {} {}", x, if neg { "~=" } else { "==" }, y))
                } else {
                    self.need("lx_eq");
                    if neg {
                        V::expr(format!("not lx_eq({}, {})", a.s, b.s))
                    } else {
                        V::call(format!("lx_eq({}, {})", a.s, b.s))
                    }
                }
            }
            BinOp::Lt => V::expr(format!("{} < {}", x, y)),
            BinOp::Le => V::expr(format!("{} <= {}", x, y)),
            BinOp::Gt => V::expr(format!("{} > {}", x, y)),
            BinOp::Ge => V::expr(format!("{} >= {}", x, y)),
            BinOp::And => V::expr(format!("{} and {}", x, y)),
            BinOp::Or => V::expr(format!("{} or {}", x, y)),
        }
    }

    /// Call of an `extern fn` that carries a `#[lua = ".."]` template.
    fn template_call(&mut self, f: &mut Fc, sig: &FnSig, args: &[&Expr]) -> V {
        let tpl = sig.decl.lua_template.clone().unwrap();
        let mut vs = self.exprs(f, args);
        // An argument used twice must be evaluated once.
        for i in 0..vs.len() {
            if tpl.matches(&format!("${}", i)).count() > 1 && !(vs[i].atom && vs[i].pure) {
                let v = vs[i].clone();
                vs[i] = self.spill(f, v);
            }
        }
        let mut out = String::new();
        let cs: Vec<char> = tpl.chars().collect();
        let mut i = 0;
        while i < cs.len() {
            if cs[i] == '$' {
                let mut j = i + 1;
                let mut num = String::new();
                while j < cs.len() && cs[j].is_ascii_digit() {
                    num.push(cs[j]);
                    j += 1;
                }
                let k: usize = num.parse().unwrap_or(0);
                out.push_str(&vs[k].paren());
                i = j;
            } else {
                out.push(cs[i]);
                i += 1;
            }
        }
        if sig.ret == Ty::Unit {
            f.emit(out);
            return V::lit("nil");
        }
        if sig.decl.nilable {
            self.need("lx_opt");
            self.unit_variants.insert("Option_None".to_string(), "None".to_string());
            return V::call(format!("lx_opt({})", out));
        }
        let atomic = template_is_atomic(&out);
        if atomic && out.ends_with(')') {
            V::call(out)
        } else if atomic {
            V::atom(out)
        } else {
            V::expr(out)
        }
    }

    fn call_args(&mut self, f: &mut Fc, args: &[&Expr]) -> Vec<String> {
        self.exprs(f, args).into_iter().map(|v| v.s).collect()
    }

    fn expr(&mut self, f: &mut Fc, e: &Expr) -> V {
        match &e.kind {
            ExprKind::Int(n) => V::lit(n.to_string()),
            ExprKind::Float(x) => V::lit(format!("{:?}", x)),
            ExprKind::Str(s) => V::lit(lua_str(s)),
            ExprKind::Bool(b) => V::lit(b.to_string()),
            ExprKind::Unit => V::lit("nil"),
            ExprKind::Ident(_) | ExprKind::Path(_) => match self.info.res.get(&e.id).cloned() {
                Some(Res::Local) => {
                    let ExprKind::Ident(n) = &e.kind else { unreachable!() };
                    let n = mangle(n);
                    V { pure: !f.mut_vars.contains(&n), s: n, atom: true, call: false }
                }
                Some(Res::Fn(lua)) => {
                    self.use_fn(&lua);
                    V::lit(lua)
                }
                Some(Res::Const(lua)) => V::atom(lua),
                Some(Res::UnitVariant { enum_name, variant }) => {
                    let name = format!("{}_{}", enum_name, variant);
                    self.unit_variants.insert(name.clone(), variant);
                    V::lit(name)
                }
                _ => {
                    self.errors.push(Diag::new("internal error: unresolved name", e.span));
                    V::lit("nil")
                }
            },
            ExprKind::Unary(op, x) => {
                let v = self.expr(f, x);
                match op {
                    UnOp::Neg => V::expr(format!("-{}", v.paren())),
                    UnOp::Not => V::expr(format!("not {}", v.paren())),
                    UnOp::Deref => v,
                }
            }
            ExprKind::Ref(_, x) => self.expr(f, x),
            ExprKind::Binary(op, l, r) => {
                if matches!(op, BinOp::And | BinOp::Or) {
                    let lv = self.expr(f, l);
                    let (pre, rv) = self.capture(f, true, |s, f| s.expr(f, r));
                    if pre.is_empty() {
                        return self.binop(*op, &Ty::Bool, &lv, &rv);
                    }
                    let t = self.new_tmp();
                    f.emit(format!("local {} = {}", t, lv.s));
                    f.emit(if *op == BinOp::And { format!("if {} then", t) } else { format!("if not {} then", t) });
                    f.lines.extend(pre);
                    f.ind += 1;
                    f.emit(format!("{} = {}", t, rv.s));
                    f.ind -= 1;
                    f.emit("end");
                    return V { s: t, atom: true, pure: false, call: false };
                }
                let vs = self.exprs(f, &[l, r]);
                let ty = self.ty(l);
                self.binop(*op, &ty, &vs[0], &vs[1])
            }
            ExprKind::Assign(..) | ExprKind::CompoundAssign(..) | ExprKind::While(..) | ExprKind::Loop(..) | ExprKind::For(..) | ExprKind::Break | ExprKind::Continue | ExprKind::Return(_) => {
                self.to_dest(f, e, &Dest::Discard);
                V::lit("nil")
            }
            ExprKind::If(..) | ExprKind::Match(..) | ExprKind::Block(..) => {
                if self.is_unit(e) {
                    self.to_dest(f, e, &Dest::Discard);
                    return V::lit("nil");
                }
                let t = self.new_tmp();
                f.emit(format!("local {}", t));
                self.to_dest(f, e, &Dest::Var(t.clone()));
                V { s: t, atom: true, pure: false, call: false }
            }
            ExprKind::Call(callee, args) => {
                let argv: Vec<&Expr> = args.iter().collect();
                match self.info.res.get(&callee.id).cloned() {
                    Some(Res::Fn(lua)) => {
                        self.use_fn(&lua);
                        if let Some(sig) = self.by_lua.get(&lua).cloned() {
                            if sig.decl.lua_template.is_some() {
                                return self.template_call(f, &sig, &argv);
                            }
                        }
                        let a = self.call_args(f, &argv);
                        V::call(format!("{}({})", lua, a.join(", ")))
                    }
                    Some(Res::Ctor { variant, .. }) => {
                        let a = self.call_args(f, &argv);
                        let mut parts = vec![format!("tag = {}", lua_str(&variant))];
                        parts.extend(a);
                        V::atom(format!("{{{}}}", parts.join(", ")))
                    }
                    _ => {
                        let mut all: Vec<&Expr> = vec![&**callee];
                        all.extend(argv);
                        let vs = self.exprs(f, &all);
                        let a: Vec<String> = vs[1..].iter().map(|v| v.s.clone()).collect();
                        V::call(format!("{}({})", vs[0].paren(), a.join(", ")))
                    }
                }
            }
            ExprKind::MethodCall(recv, _, args) => match self.info.res.get(&e.id).cloned() {
                Some(Res::Clone) => {
                    let v = self.expr(f, recv);
                    if self.ty(recv).is_prim() {
                        v
                    } else {
                        self.need("lx_clone");
                        V::call(format!("lx_clone({})", v.s))
                    }
                }
                Some(Res::Method { lua, assign }) => {
                    if assign {
                        self.to_dest(f, e, &Dest::Discard);
                        return V::lit("nil");
                    }
                    self.use_fn(&lua);
                    if let Some(sig) = self.by_lua.get(&lua).cloned() {
                        if sig.decl.lua_template.is_some() {
                            let mut all: Vec<&Expr> = vec![&**recv];
                            all.extend(args.iter());
                            return self.template_call(f, &sig, &all);
                        }
                    }
                    // Inline methods whose body is just `self`.
                    if let Some(sig) = self.by_lua.get(&lua) {
                        if let Some(b) = &sig.decl.body {
                            if b.stmts.is_empty() && matches!(b.tail.as_deref(), Some(Expr { kind: ExprKind::Ident(n), .. }) if n == "self") && args.is_empty() {
                                return self.expr(f, recv);
                            }
                        }
                    }
                    let mut all: Vec<&Expr> = vec![&**recv];
                    all.extend(args.iter());
                    let a = self.call_args(f, &all);
                    V::call(format!("{}({})", lua, a.join(", ")))
                }
                _ => {
                    self.errors.push(Diag::new("internal error: unresolved method", e.span));
                    V::lit("nil")
                }
            },
            ExprKind::Field(b, n) => {
                let v = self.expr(f, b);
                V::atom(format!("{}.{}", v.paren(), field_name(n)))
            }
            ExprKind::TupleField(b, i) => {
                let v = self.expr(f, b);
                V::atom(format!("{}[{}]", v.paren(), i + 1))
            }
            ExprKind::Index(b, i) => {
                let vs = self.exprs(f, &[b, i]);
                if matches!(self.info.expr_ty[b.id], Ty::Adt(ref n, _) if n == "HashMap") {
                    self.need("lx_map_get");
                    V::call(format!("lx_map_get({}.d, {})", vs[0].paren(), vs[1].s).replace(".d, ", ", ").replace("lx_map_get(", "lx_map_get("))
                } else {
                    self.need("lx_index");
                    V::call(format!("lx_index({}, {})", vs[0].s, vs[1].s))
                }
            }
            ExprKind::Cast(x, _) => {
                let v = self.expr(f, x);
                let from = self.ty(x);
                let to = self.ty(e);
                match (from, to) {
                    (Ty::Float, Ty::Int) => {
                        self.need("lx_f2i");
                        V::call(format!("lx_f2i({})", v.s))
                    }
                    (Ty::Bool, Ty::Int) => V::expr(format!("{} and 1 or 0", v.paren())),
                    _ => v,
                }
            }
            ExprKind::Try(x) => {
                let v = self.expr(f, x);
                let t = self.new_tmp();
                f.emit(format!("local {} = {}", t, v.s));
                let bad = match self.info.expr_ty[x.id].clone() {
                    Ty::Adt(n, _) if n == "Option" => "None",
                    _ => "Err",
                };
                f.emit(format!("if {}.tag == \"{}\" then return {} end", t, bad, t));
                V::atom(format!("{}[1]", t))
            }
            ExprKind::Closure(params, _, body) => {
                let mut fc = Fc::new(1);
                fc.mut_vars = f.mut_vars.clone();
                let mut names = vec![];
                let mut binds: Vec<(Pat, String)> = vec![];
                for (p, _) in params {
                    match &p.kind {
                        PatKind::Bind(n, m) if !matches!(self.info.pat_res.get(&p.id), Some(PatRes::Variant { .. })) => {
                            let n = mangle(n);
                            if *m {
                                fc.mut_vars.insert(n.clone());
                            }
                            names.push(n);
                        }
                        PatKind::Wild => names.push("_".into()),
                        _ => {
                            let t = self.new_tmp();
                            names.push(t.clone());
                            binds.push((p.clone(), t));
                        }
                    }
                }
                for (p, t) in &binds {
                    self.bind_pat(&mut fc, p, t);
                }
                self.to_dest(&mut fc, body, &Dest::Return);
                let pad = "  ".repeat(f.ind);
                let _ = pad;
                V::atom(format!("function({})\n{}\nend", names.join(", "), fc.lines.join("\n")))
            }
            ExprKind::StructLit(_, fields) => {
                let es: Vec<&Expr> = fields.iter().map(|(_, e)| e).collect();
                let vs = self.exprs(f, &es);
                let parts: Vec<String> = fields.iter().zip(vs).map(|((n, _), v)| format!("{} = {}", field_name(n), v.s)).collect();
                V::atom(format!("{{{}}}", parts.join(", ")))
            }
            ExprKind::VariantLit(_, fields) => {
                let Some(Res::Ctor { variant, .. }) = self.info.res.get(&e.id).cloned() else { return V::lit("nil") };
                let es: Vec<&Expr> = fields.iter().map(|(_, e)| e).collect();
                let vs = self.exprs(f, &es);
                let mut parts = vec![format!("tag = {}", lua_str(&variant))];
                parts.extend(fields.iter().zip(vs).map(|((n, _), v)| format!("{} = {}", field_name(n), v.s)));
                V::atom(format!("{{{}}}", parts.join(", ")))
            }
            ExprKind::Tuple(items) => {
                let es: Vec<&Expr> = items.iter().collect();
                let vs = self.call_args(f, &es);
                V::atom(format!("{{{}}}", vs.join(", ")))
            }
            ExprKind::Array(items) => {
                let es: Vec<&Expr> = items.iter().collect();
                let vs = self.call_args(f, &es);
                let mut parts = vec![format!("n = {}", items.len())];
                parts.extend(vs);
                V::atom(format!("{{{}}}", parts.join(", ")))
            }
            ExprKind::Range(Some(a), Some(b), incl) => {
                let vs = self.exprs(f, &[a, b]);
                let hi = if *incl { format!("{} + 1", vs[1].paren()) } else { vs[1].s.clone() };
                V::atom(format!("{{lo = {}, hi = {}}}", vs[0].s, hi))
            }
            ExprKind::Range(..) => V::lit("nil"),
            ExprKind::Macro(name, pieces, args) => self.gen_macro(f, e, name, pieces, args),
            ExprKind::Builtin(name, args) => match name.as_str() {
                "vec_repeat" => {
                    let vs = self.exprs(f, &[&args[0], &args[1]]);
                    self.need("lx_vec_repeat");
                    V::call(format!("lx_vec_repeat({}, {})", vs[0].s, vs[1].s))
                }
                "assert" => {
                    let c = self.expr(f, &args[0]);
                    self.need("lx_panic");
                    let msg = match args.get(1) {
                        Some(m) => {
                            let mv = self.expr(f, m);
                            mv.s
                        }
                        None => lua_str("assertion failed"),
                    };
                    f.emit(format!("if not {} then lx_panic({}) end", c.paren(), msg));
                    V::lit("nil")
                }
                _ => {
                    // assert_eq / assert_ne
                    let vs = self.exprs(f, &[&args[0], &args[1]]);
                    let (a, b) = (self.spill(f, vs[0].clone()), self.spill(f, vs[1].clone()));
                    let ty = self.ty(&args[0]);
                    let cmp = self.binop(BinOp::Eq, &ty, &a, &b);
                    let df = self.dbg_fn(&ty);
                    self.need("lx_panic");
                    let neg = name == "assert_ne";
                    let cond = if neg { cmp.paren() } else { format!("not {}", cmp.paren()) };
                    let what = if neg { "left != right" } else { "left == right" };
                    f.emit(format!("if {} then lx_panic(\"assertion failed: {}\\n  left: \" .. {}({}) .. \"\\n right: \" .. {}({})) end", cond, what, df, a.s, df, b.s));
                    V::lit("nil")
                }
            },
        }
    }

    // ------------------------------------------------------------ formatting

    fn dbg_fn(&mut self, ty: &Ty) -> String {
        match ty {
            Ty::Int => {
                self.need("lx_i2s");
                "lx_i2s".into()
            }
            Ty::Float => {
                self.need("lx_f2d");
                "lx_f2d".into()
            }
            Ty::Bool => "tostring".into(),
            Ty::Str => {
                self.need("lx_qstr");
                "lx_qstr".into()
            }
            Ty::Unit => {
                self.need("lx_unit_s");
                "lx_unit_s".into()
            }
            Ty::Param(_) | Ty::Var(_) | Ty::Fn(..) | Ty::Never => {
                self.need("lx_dbg");
                "lx_dbg".into()
            }
            _ => {
                let key = self.ck.subst.show(ty);
                if let Some(n) = self.dbg_names.get(&key) {
                    return n.clone();
                }
                let name = format!("lx_dbg{}", self.dbg_names.len() + 1);
                self.dbg_names.insert(key, name.clone());
                let code = self.dbg_code(ty);
                self.dbg_defs.push((name.clone(), code));
                name
            }
        }
    }

    fn dbg_code(&mut self, ty: &Ty) -> String {
        match ty {
            Ty::Tuple(ts) => {
                let fs: Vec<String> = ts.iter().map(|t| self.dbg_fn(t)).collect();
                let parts: Vec<String> = fs.iter().enumerate().map(|(i, f)| format!("{}(v[{}])", f, i + 1)).collect();
                format!("function(v) return \"(\" .. {} .. \")\" end", parts.join(" .. \", \" .. "))
            }
            Ty::Adt(n, args) if n == "Vec" => {
                let f = self.dbg_fn(&args[0]);
                format!("function(v) local p = {{}} for i = 1, v.n do p[i] = {}(v[i]) end return \"[\" .. table.concat(p, \", \") .. \"]\" end", f)
            }
            Ty::Adt(n, args) if n == "HashMap" => {
                let (fk, fv) = (self.dbg_fn(&args[0]), self.dbg_fn(&args[1]));
                format!("function(m) local p = {{}} for k, x in pairs(m.d) do p[#p + 1] = {}(k) .. \": \" .. {}(x) end return \"{{\" .. table.concat(p, \", \") .. \"}}\" end", fk, fv)
            }
            Ty::Adt(n, args) if self.ck.structs.contains_key(n) => {
                let def = &self.ck.structs[n];
                let map: HashMap<String, Ty> = def.generics.iter().cloned().zip(args.iter().cloned()).collect();
                let fields: Vec<(String, Ty)> = def.fields.iter().map(|(fname, t)| (fname.clone(), subst_params(t, &map))).collect();
                if n == "Range" {
                    let f = self.dbg_fn(&fields[0].1);
                    return format!("function(v) return {}(v.lo) .. \"..\" .. {}(v.hi) end", f, f);
                }
                let mut parts = vec![];
                for (fname, t) in &fields {
                    let f = self.dbg_fn(t);
                    parts.push(format!("\"{}: \" .. {}(v.{})", fname, f, field_name(fname)));
                }
                if self.ck.structs[n].opaque {
                    return format!("function(v) return \"<{}>\" end", n);
                }
                if parts.is_empty() {
                    return format!("function(v) return \"{}\" end", n);
                }
                format!("function(v) return \"{} {{ \" .. {} .. \" }}\" end", n, parts.join(" .. \", \" .. "))
            }
            Ty::Adt(n, args) if self.ck.enums.contains_key(n) => {
                let def = &self.ck.enums[n];
                let map: HashMap<String, Ty> = def.generics.iter().cloned().zip(args.iter().cloned()).collect();
                let mut arms: Vec<(String, Vec<Ty>, Option<Vec<String>>)> = vec![];
                for v in &def.variants {
                    match &v.kind {
                        VKind::Unit => arms.push((v.name.clone(), vec![], None)),
                        VKind::Tuple(ts) => arms.push((v.name.clone(), ts.iter().map(|t| subst_params(t, &map)).collect(), None)),
                        VKind::Struct(fs) => arms.push((v.name.clone(), fs.iter().map(|(_, t)| subst_params(t, &map)).collect(), Some(fs.iter().map(|(n, _)| n.clone()).collect()))),
                    }
                }
                let mut code = String::from("function(v)\n");
                for (i, (vn, tys, names)) in arms.iter().enumerate() {
                    code.push_str(&format!("  {} v.tag == {} then\n", if i == 0 { "if" } else { "elseif" }, lua_str(vn)));
                    if tys.is_empty() {
                        code.push_str(&format!("    return {}\n", lua_str(vn)));
                    } else if let Some(names) = names {
                        let mut parts = vec![];
                        for (t, fname) in tys.iter().zip(names) {
                            let f = self.dbg_fn(t);
                            parts.push(format!("\"{}: \" .. {}(v.{})", fname, f, field_name(fname)));
                        }
                        code.push_str(&format!("    return \"{} {{ \" .. {} .. \" }}\"\n", vn, parts.join(" .. \", \" .. ")));
                    } else {
                        let mut parts = vec![];
                        for (j, t) in tys.iter().enumerate() {
                            let f = self.dbg_fn(t);
                            parts.push(format!("{}(v[{}])", f, j + 1));
                        }
                        code.push_str(&format!("    return \"{}(\" .. {} .. \")\"\n", vn, parts.join(" .. \", \" .. ")));
                    }
                }
                code.push_str("  end\nend");
                code
            }
            _ => {
                self.need("lx_dbg");
                "lx_dbg".to_string()
            }
        }
    }

    fn fmt_arg(&mut self, ty: &Ty, spec: FmtSpec, v: &V) -> String {
        match spec {
            FmtSpec::Debug => {
                let f = self.dbg_fn(ty);
                format!("{}({})", f, v.s)
            }
            FmtSpec::Prec(n) => {
                self.need("lx_fmt_prec");
                format!("lx_fmt_prec({}, {})", v.s, n)
            }
            FmtSpec::Display => match ty {
                Ty::Int => {
                    self.need("lx_i2s");
                    format!("lx_i2s({})", v.s)
                }
                Ty::Float => {
                    self.need("lx_f2s");
                    format!("lx_f2s({})", v.s)
                }
                Ty::Bool => format!("tostring({})", v.s),
                _ => v.paren(),
            },
        }
    }

    fn gen_macro(&mut self, f: &mut Fc, e: &Expr, name: &str, pieces: &[FmtPiece], args: &[Expr]) -> V {
        let es: Vec<&Expr> = args.iter().collect();
        let vs = self.exprs(f, &es);
        let mut parts: Vec<String> = vec![];
        for p in pieces {
            match p {
                FmtPiece::Lit(s) => parts.push(lua_str(s)),
                FmtPiece::Arg(i, spec) => {
                    let ty = self.ty(&args[*i]);
                    parts.push(self.fmt_arg(&ty, *spec, &vs[*i]));
                }
            }
        }
        let text = if parts.is_empty() { "\"\"".to_string() } else { parts.join(" .. ") };
        let _ = e;
        match name {
            "format" => V::expr(text),
            "println" => V::call(format!("print({})", text)),
            "print" => {
                self.need("lx_write");
                V::call(format!("lx_write({})", text))
            }
            "eprintln" => {
                self.need("lx_eprint");
                V::call(format!("lx_eprint({})", text))
            }
            _ => {
                self.need("lx_panic");
                let default = match name {
                    "unreachable" => "internal error: entered unreachable code",
                    "todo" => "not yet implemented",
                    _ => "explicit panic",
                };
                let msg = if pieces.is_empty() { lua_str(default) } else { text };
                V::call(format!("lx_panic({})", msg))
            }
        }
    }
}
