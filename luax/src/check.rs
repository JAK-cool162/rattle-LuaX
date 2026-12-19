//! Type checker: name resolution, inference, mutability, exhaustiveness.
use crate::ast::*;
use crate::diag::{Diag, Span};
use crate::exhaust::{self, Ctor, DPat, EnumShapes};
use crate::names::{mangle, similar};
use crate::types::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub struct StructDef {
    pub opaque: bool,
    pub generics: Vec<String>,
    pub fields: Vec<(String, Ty)>,
}
pub enum VKind {
    Unit,
    Tuple(Vec<Ty>),
    Struct(Vec<(String, Ty)>),
}
pub struct VariantDef {
    pub name: String,
    pub kind: VKind,
}
pub struct EnumDef {
    pub generics: Vec<String>,
    pub variants: Vec<VariantDef>,
}

#[derive(Clone)]
pub struct FnSig {
    pub lua: String,
    pub generics: Vec<String>,
    pub has_self: bool,
    pub self_kind: Option<SelfKind>,
    pub params: Vec<Ty>, // includes self first
    pub ret: Ty,
    pub assign: bool,
    pub decl: Rc<FnDecl>,
    pub self_ty: Option<Ty>,
    pub src: usize,
    pub is_extern: bool,
}

#[derive(Clone, Debug)]
pub enum Res {
    Local,
    Fn(String),
    Const(String),
    UnitVariant { enum_name: String, variant: String },
    Ctor { enum_name: String, variant: String },
    Method { lua: String, assign: bool },
    Clone,
}

#[derive(Clone, Debug)]
pub enum PatRes {
    Variant { enum_name: String, variant: String },
    Struct { name: String },
}

#[derive(Default)]
pub struct Info {
    pub expr_ty: Vec<Ty>,
    pub expr_span: Vec<Span>,
    pub pat_ty: Vec<Ty>,
    pub res: HashMap<Id, Res>,
    pub pat_res: HashMap<Id, PatRes>,
}

struct Local {
    ty: Ty,
    mutable: bool,
}

enum Callee {
    Variant { enum_name: String, variant: String, fields: Vec<Ty>, result: Ty },
    Fn { lua: String, params: Vec<Ty>, ret: Ty },
    Expr(Ty),
}

enum PendingKind {
    Numeric { allow_str: bool, op: &'static str },
    Display,
    Debug,
    Prec,
    NotFn,
    NoMutPrim,
}
struct Pending {
    ty: Ty,
    span: Span,
    kind: PendingKind,
}
struct PendingMatch {
    span: Span,
    pats: Vec<Pat>,
    what: &'static str,
}

pub struct Checker {
    pub subst: Subst,
    pub structs: HashMap<String, StructDef>,
    pub enums: HashMap<String, EnumDef>,
    pub fns: HashMap<String, FnSig>,
    pub methods: HashMap<(String, String), Vec<FnSig>>,
    pub consts: HashMap<String, (Ty, String)>,
    pub info: Info,
    pub errors: Vec<(usize, Diag)>,
    type_arity: HashMap<String, usize>,
    scopes: Vec<HashMap<String, Local>>,
    rets: Vec<Ty>,
    loops: Vec<bool>,
    self_ty: Option<Ty>,
    generics: Vec<String>,
    pending: Vec<Pending>,
    pending_matches: Vec<PendingMatch>,
    touched: Vec<Id>,
    touched_pats: Vec<Id>,
    cur_src: usize,
    failed_fns: HashSet<String>,
}

type CResult<T> = Result<T, Diag>;

const BUILTIN_TYPES: &[(&str, usize)] = &[("Vec", 1), ("HashMap", 2)];
const IMPORTED_VARIANTS: &[(&str, &str)] = &[("Some", "Option"), ("None", "Option"), ("Ok", "Result"), ("Err", "Result")];

fn head_of(t: &Ty) -> Option<String> {
    Some(match t {
        Ty::Adt(n, _) => n.clone(),
        Ty::Int => "int".into(),
        Ty::Float => "float".into(),
        Ty::Bool => "bool".into(),
        Ty::Str => "str".into(),
        Ty::Tuple(_) => "tuple".into(),
        _ => return None,
    })
}

fn prim_name(n: &str) -> Option<Ty> {
    Some(match n {
        "int" | "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "usize" | "isize" => Ty::Int,
        "float" | "f32" | "f64" => Ty::Float,
        "bool" => Ty::Bool,
        "str" | "String" | "char" => Ty::Str,
        _ => return None,
    })
}

impl Checker {
    pub fn new(node_count: usize) -> Checker {
        let mut type_arity = HashMap::new();
        for (n, a) in BUILTIN_TYPES {
            type_arity.insert(n.to_string(), *a);
        }
        Checker {
            subst: Subst::default(),
            structs: HashMap::new(),
            enums: HashMap::new(),
            fns: HashMap::new(),
            methods: HashMap::new(),
            consts: HashMap::new(),
            info: Info { expr_ty: vec![Ty::Unit; node_count], expr_span: vec![Span::default(); node_count], pat_ty: vec![Ty::Unit; node_count], ..Default::default() },
            errors: Vec::new(),
            type_arity,
            scopes: Vec::new(),
            rets: Vec::new(),
            loops: Vec::new(),
            self_ty: None,
            generics: Vec::new(),
            pending: Vec::new(),
            pending_matches: Vec::new(),
            touched: Vec::new(),
            touched_pats: Vec::new(),
            cur_src: 0,
            failed_fns: HashSet::new(),
        }
    }

    fn err_at(&mut self, d: Diag) {
        if !d.silent {
            self.errors.push((self.cur_src, d));
        }
    }

    // ---------------------------------------------------------------- declarations

    pub fn declare(&mut self, prog: &Program, src: usize) {
        self.cur_src = src;
        // Pass 1: type names.
        for it in &prog.items {
            let (name, n, span) = match it {
                Item::Struct(s) => (&s.name, s.generics.len(), s.span),
                Item::Enum(e) => (&e.name, e.generics.len(), e.span),
                _ => continue,
            };
            if self.type_arity.contains_key(name) || prim_name(name).is_some() {
                self.err_at(Diag::new(format!("the type `{}` is defined multiple times", name), span));
                continue;
            }
            self.type_arity.insert(name.clone(), n);
        }
        // Pass 2: struct fields and variants.
        for it in &prog.items {
            match it {
                Item::Struct(s) => {
                    self.generics = s.generics.clone();
                    let mut fields = Vec::new();
                    for (f, te) in &s.fields {
                        match self.conv(te) {
                            Ok(t) => fields.push((f.clone(), t)),
                            Err(d) => self.err_at(d),
                        }
                    }
                    self.structs.insert(s.name.clone(), StructDef { opaque: s.opaque, generics: s.generics.clone(), fields });
                }
                Item::Enum(e) => {
                    self.generics = e.generics.clone();
                    let mut variants = Vec::new();
                    let mut seen = HashSet::new();
                    for v in &e.variants {
                        if !seen.insert(v.name.clone()) {
                            self.err_at(Diag::new(format!("variant `{}` is defined multiple times", v.name), v.span));
                        }
                        let kind = match &v.kind {
                            VariantKind::Unit => VKind::Unit,
                            VariantKind::Tuple(ts) => {
                                let mut out = Vec::new();
                                for t in ts {
                                    match self.conv(t) {
                                        Ok(t) => out.push(t),
                                        Err(d) => self.err_at(d),
                                    }
                                }
                                VKind::Tuple(out)
                            }
                            VariantKind::Struct(fs) => {
                                let mut out = Vec::new();
                                for (n, t) in fs {
                                    match self.conv(t) {
                                        Ok(t) => out.push((n.clone(), t)),
                                        Err(d) => self.err_at(d),
                                    }
                                }
                                VKind::Struct(out)
                            }
                        };
                        variants.push(VariantDef { name: v.name.clone(), kind });
                    }
                    self.enums.insert(e.name.clone(), EnumDef { generics: e.generics.clone(), variants });
                }
                _ => {}
            }
        }
        self.generics.clear();
        // Pass 3: function signatures and constants.
        for it in &prog.items {
            match it {
                Item::Fn(f) => {
                    self.generics.clear();
                    self.self_ty = None;
                    match self.sig_of(f, None, src) {
                        Ok(sig) => {
                            if self.fns.contains_key(&sig.lua) || self.methods.contains_key(&(String::new(), sig.lua.clone())) {
                                self.err_at(Diag::new(format!("the function `{}` is defined multiple times", f.name), f.span));
                            } else {
                                self.fns.insert(sig.lua.clone(), sig);
                            }
                        }
                        Err(d) => {
                            self.failed_fns.insert(f.name.clone());
                            self.err_at(d)
                        }
                    }
                }
                Item::Impl(im) => self.declare_impl(im, src),
                Item::Const(c) => {
                    self.generics.clear();
                    match self.conv(&c.ty) {
                        Ok(t) => {
                            if self.consts.contains_key(&c.name) {
                                self.err_at(Diag::new(format!("the constant `{}` is defined multiple times", c.name), c.span));
                            }
                            self.consts.insert(c.name.clone(), (t, mangle(&c.name)));
                        }
                        Err(d) => self.err_at(d),
                    }
                }
                _ => {}
            }
        }
        self.generics.clear();
    }

    fn declare_impl(&mut self, im: &ImplDecl, src: usize) {
        self.generics = im.generics.clone();
        self.self_ty = None;
        let self_ty = match self.conv(&im.self_ty) {
            Ok(t) => t,
            Err(d) => {
                self.err_at(d);
                return;
            }
        };
        let Some(head) = head_of(&self_ty) else {
            self.err_at(Diag::new("cannot define methods on this type", im.span));
            return;
        };
        self.self_ty = Some(self_ty.clone());
        for f in &im.fns {
            match self.sig_of(f, Some((&head, &self_ty, &im.generics)), src) {
                Ok(mut sig) => {
                    let key = (head.clone(), f.name.clone());
                    let list = self.methods.entry(key).or_default();
                    // Overloads by self type (e.g. `impl Vec<int>` and `impl Vec<float>`).
                    if !list.is_empty() {
                        if sig.is_extern {
                            self.errors.push((src, Diag::new(format!("`{}::{}` is defined multiple times", head, f.name), f.span)));
                            continue;
                        }
                        let mut probe = Subst::default();
                        let mut clash = false;
                        for other in list.iter() {
                            let a = inst_with(&mut probe, &sig.self_ty.clone().unwrap(), &sig.generics);
                            let b = inst_with(&mut probe, &other.self_ty.clone().unwrap(), &other.generics);
                            if probe.try_unify(&a, &b) {
                                clash = true;
                            }
                        }
                        if clash {
                            self.errors.push((src, Diag::new(format!("`{}::{}` is defined multiple times", head, f.name), f.span)));
                            continue;
                        }
                        sig.lua = format!("{}_{}", sig.lua, list.len() + 1);
                    }
                    list.push(sig);
                }
                Err(d) => self.errors.push((src, d)),
            }
        }
        self.generics.clear();
        self.self_ty = None;
    }

    fn sig_of(&mut self, f: &FnDecl, imp: Option<(&str, &Ty, &Vec<String>)>, src: usize) -> CResult<FnSig> {
        let mut generics: Vec<String> = imp.map(|(_, _, g)| g.clone()).unwrap_or_default();
        for g in &f.generics {
            if generics.contains(g) {
                return Err(Diag::new(format!("generic parameter `{}` is declared twice", g), f.span));
            }
            generics.push(g.clone());
        }
        self.generics = generics.clone();
        let mut params = Vec::new();
        let mut self_ty_out = None;
        if let Some(st) = imp.map(|(_, t, _)| t) {
            self_ty_out = Some(st.clone());
            if f.self_param.is_some() {
                params.push(st.clone());
            }
        } else if f.self_param.is_some() {
            return Err(Diag::new("`self` parameter is only allowed in `impl` blocks", f.span));
        }
        let mut seen = HashSet::new();
        for p in &f.params {
            if !seen.insert(p.name.clone()) {
                return Err(Diag::new(format!("parameter `{}` is declared twice", p.name), p.span));
            }
            params.push(self.conv(&p.ty)?);
        }
        let ret = match &f.ret {
            Some(t) => self.conv(t)?,
            None => Ty::Unit,
        };
        let is_extern = f.body.is_none();
        if f.lua_template.is_some() && !is_extern {
            return Err(Diag::new("`#[lua = ..]` only applies to `extern fn`", f.span));
        }
        if f.nilable {
            let ok = matches!(&ret, Ty::Adt(n, _) if n == "Option");
            if !ok || f.lua_template.is_none() {
                return Err(Diag::new("`#[nilable]` needs a `#[lua = ..]` template and a return type of `Option<T>`", f.span));
            }
        }
        if let Some(t) = &f.lua_template {
            let n = params.len();
            for (i, _) in t.match_indices('$') {
                let digits: String = t[i + 1..].chars().take_while(|c| c.is_ascii_digit()).collect();
                match digits.parse::<usize>() {
                    Ok(k) if k < n => {}
                    _ => return Err(Diag::new(format!("the template `{}` refers to an argument that does not exist (this function has {} argument(s), numbered $0..)", t, n), f.span)),
                }
            }
        }
        let lua = match imp {
            Some((head, _, _)) => format!("{}_{}", head, f.name),
            None if is_extern && src == 0 => f.name.clone(), // binds a global of the host
            None => mangle(&f.name),
        };
        Ok(FnSig { lua, generics, has_self: f.self_param.is_some(), self_kind: f.self_param.map(|s| s.0), params, ret, assign: f.assign, decl: Rc::new(f.clone()), self_ty: self_ty_out, src, is_extern })
    }

    fn conv(&mut self, te: &TypeExpr) -> CResult<Ty> {
        match te {
            TypeExpr::Tuple(ts, _) => {
                if ts.is_empty() {
                    return Ok(Ty::Unit);
                }
                let mut out = Vec::new();
                for t in ts {
                    out.push(self.conv(t)?);
                }
                Ok(Ty::Tuple(out))
            }
            TypeExpr::Fn(ps, r, _) => {
                let mut out = Vec::new();
                for p in ps {
                    out.push(self.conv(p)?);
                }
                Ok(Ty::Fn(out, Box::new(self.conv(r)?)))
            }
            TypeExpr::Ref(m, inner, sp) => {
                let t = self.conv(inner)?;
                if *m && (t.is_prim() || matches!(t, Ty::Param(_))) {
                    return Err(Diag::new(format!("`&mut {}` is not supported: numbers, booleans and strings are passed by value in Luau", self.subst.show(&t)), *sp).note("return the new value, or put it in a struct"));
                }
                Ok(t)
            }
            TypeExpr::Path(name, args, sp) => {
                let mut targs = Vec::new();
                for a in args {
                    targs.push(self.conv(a)?);
                }
                if let Some(p) = prim_name(name) {
                    if !targs.is_empty() {
                        return Err(Diag::new(format!("type `{}` takes no type arguments", name), *sp));
                    }
                    return Ok(p);
                }
                if name == "Self" {
                    return self.self_ty.clone().ok_or_else(|| Diag::new("`Self` is only available inside `impl` blocks", *sp));
                }
                if self.generics.contains(name) {
                    if !targs.is_empty() {
                        return Err(Diag::new(format!("type parameter `{}` takes no type arguments", name), *sp));
                    }
                    return Ok(Ty::Param(name.clone()));
                }
                match self.type_arity.get(name) {
                    Some(&n) if n == targs.len() => Ok(Ty::Adt(name.clone(), targs)),
                    Some(&n) => Err(Diag::new(format!("type `{}` expects {} type argument(s), found {}", name, n, targs.len()), *sp)),
                    None => {
                        let mut d = Diag::new(format!("cannot find type `{}` in this scope", name), *sp);
                        let cands = self.type_arity.keys().cloned().chain(["int", "float", "bool", "str"].map(String::from));
                        if let Some(s) = similar(name, cands) {
                            d = d.note(format!("a type with a similar name exists: `{}`", s));
                        }
                        Err(d)
                    }
                }
            }
        }
    }

    // ---------------------------------------------------------------- bodies

    pub fn check_bodies(&mut self, prog: &Program, src: usize) {
        self.cur_src = src;
        for it in &prog.items {
            match it {
                Item::Fn(f) => {
                    let Some(sig) = self.fns.get(&if f.body.is_none() && src == 0 { f.name.clone() } else { mangle(&f.name) }).cloned() else { continue };
                    if Rc::ptr_eq(&sig.decl, &sig.decl) && sig.decl.span != f.span {
                        continue; // a duplicate that was rejected
                    }
                    self.check_fn(f, &sig);
                }
                Item::Impl(im) => {
                    for f in &im.fns {
                        let head = {
                            self.generics = im.generics.clone();
                            self.self_ty = None;
                            match self.conv(&im.self_ty).ok().and_then(|t| head_of(&t)) {
                                Some(h) => h,
                                None => continue,
                            }
                        };
                        let sig = self.methods.get(&(head, f.name.clone())).and_then(|l| l.iter().find(|s| s.decl.span == f.span)).cloned();
                        if let Some(sig) = sig {
                            self.check_fn(f, &sig);
                        }
                    }
                }
                Item::Const(c) => {
                    self.generics.clear();
                    self.self_ty = None;
                    let Some((ty, _)) = self.consts.get(&c.name).cloned() else { continue };
                    self.begin_fn();
                    let r = self.check_expr(&c.value, Some(&ty)).and_then(|t| self.coerce(c.value.span, &t, &ty));
                    self.end_fn(r.err());
                }
                _ => {}
            }
        }
    }

    fn begin_fn(&mut self) {
        self.scopes = vec![HashMap::new()];
        self.rets.clear();
        self.loops.clear();
        self.pending.clear();
        self.pending_matches.clear();
        self.touched.clear();
        self.touched_pats.clear();
    }

    fn end_fn(&mut self, err: Option<Diag>) {
        if let Some(d) = err {
            self.err_at(d);
            return;
        }
        if let Err(d) = self.run_pending() {
            self.err_at(d);
        }
    }

    fn check_fn(&mut self, f: &FnDecl, sig: &FnSig) {
        let Some(body) = &f.body else { return };
        self.begin_fn();
        self.generics = sig.generics.clone();
        self.self_ty = sig.self_ty.clone();
        let mut pi = 0;
        if let Some((kind, mut_self)) = f.self_param {
            self.declare_local("self", sig.params[0].clone(), kind == SelfKind::RefMut || mut_self);
            pi = 1;
        }
        for (i, p) in f.params.iter().enumerate() {
            let m = p.mutable || matches!(p.ty, TypeExpr::Ref(true, ..));
            self.declare_local(&p.name, sig.params[pi + i].clone(), m);
        }
        self.rets.push(sig.ret.clone());
        let r = self.check_block(body, Some(&sig.ret)).and_then(|t| self.coerce(body.tail.as_ref().map(|e| e.span).unwrap_or(f.span), &t, &sig.ret).map_err(|d| {
            if body.tail.is_none() && sig.ret != Ty::Unit {
                Diag::new(format!("mismatched types: function `{}` returns `{}` but its body ends without a value", f.name, self.subst.show(&sig.ret)), f.span).note("remove the trailing `;` or add a `return`")
            } else {
                d
            }
        }));
        self.end_fn(r.err());
        self.generics.clear();
        self.self_ty = None;
    }

    fn declare_local(&mut self, name: &str, ty: Ty, mutable: bool) {
        self.scopes.last_mut().unwrap().insert(name.to_string(), Local { ty, mutable });
    }

    fn lookup(&self, name: &str) -> Option<&Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    // ---------------------------------------------------------------- helpers

    fn show(&self, t: &Ty) -> String {
        self.subst.show(t)
    }

    fn mismatch(&self, span: Span, got: &Ty, want: &Ty) -> Diag {
        Diag::new(format!("mismatched types: expected `{}`, found `{}`", self.show(want), self.show(got)), span)
    }

    fn coerce(&mut self, span: Span, got: &Ty, want: &Ty) -> CResult<()> {
        if self.subst.unify(got, want) {
            Ok(())
        } else {
            Err(self.mismatch(span, got, want))
        }
    }

    fn join(&mut self, span: Span, a: &Ty, b: &Ty, what: &str) -> CResult<Ty> {
        let (ra, rb) = (self.subst.shallow(a), self.subst.shallow(b));
        if ra == Ty::Never {
            return Ok(rb);
        }
        if rb == Ty::Never {
            return Ok(ra);
        }
        if self.subst.unify(&ra, &rb) {
            Ok(ra)
        } else {
            Err(Diag::new(format!("{} have incompatible types: `{}` and `{}`", what, self.show(&ra), self.show(&rb)), span))
        }
    }

    fn fresh(&mut self) -> Ty {
        self.subst.fresh()
    }

    fn instantiate(&mut self, generics: &[String]) -> HashMap<String, Ty> {
        generics.iter().map(|g| (g.clone(), self.subst.fresh())).collect()
    }

    fn record(&mut self, e: &Expr, t: &Ty) {
        self.info.expr_ty[e.id] = t.clone();
        self.info.expr_span[e.id] = e.span;
        self.touched.push(e.id);
    }

    fn pend(&mut self, ty: &Ty, span: Span, kind: PendingKind) {
        self.pending.push(Pending { ty: ty.clone(), span, kind });
    }

    fn place_mut_check(&self, e: &Expr, verb: &str) -> CResult<()> {
        match &e.kind {
            ExprKind::Ident(n) => match self.lookup(n) {
                Some(l) if !l.mutable => Err(Diag::new(format!("cannot {} `{}`, as it is not declared as mutable", verb, n), e.span).note(format!("declare it with `let mut {}` (or take `&mut`)", n))),
                _ => Ok(()),
            },
            ExprKind::Field(b, _) | ExprKind::TupleField(b, _) | ExprKind::Index(b, _) | ExprKind::Unary(UnOp::Deref, b) | ExprKind::Ref(_, b) => self.place_mut_check(b, verb),
            _ => Ok(()),
        }
    }

    // ---------------------------------------------------------------- blocks and statements

    fn check_block(&mut self, b: &Block, expected: Option<&Ty>) -> CResult<Ty> {
        self.scopes.push(HashMap::new());
        let r = self.check_block_inner(b, expected);
        self.scopes.pop();
        r
    }

    fn check_block_inner(&mut self, b: &Block, expected: Option<&Ty>) -> CResult<Ty> {
        let mut diverges = false;
        for s in &b.stmts {
            match s {
                Stmt::Let { pat, ty, init, span } => {
                    let declared = match ty {
                        Some(te) => Some(self.conv(te)?),
                        None => None,
                    };
                    let Some(init) = init else {
                        return Err(Diag::new("`let` without an initial value is not supported", *span).note("give it a value; Luau would otherwise leave it `nil`"));
                    };
                    let it = self.check_expr(init, declared.as_ref())?;
                    let t = match declared {
                        Some(d) => {
                            self.coerce(init.span, &it, &d)?;
                            d
                        }
                        None => it.clone(),
                    };
                    if self.subst.shallow(&it) == Ty::Never {
                        diverges = true;
                    }
                    let mut binds = Vec::new();
                    self.check_pat(pat, &t, &mut binds)?;
                    self.pending_matches.push(PendingMatch { span: pat.span, pats: vec![pat.clone()], what: "`let`" });
                    let by_mut_ref = matches!(init.kind, ExprKind::Ref(true, _)) || matches!(ty, Some(TypeExpr::Ref(true, ..)));
                    for (n, bt, m) in binds {
                        self.declare_local(&n, bt, m || by_mut_ref);
                    }
                }
                Stmt::Expr(e) => {
                    let t = self.check_expr(e, None)?;
                    if self.subst.shallow(&t) == Ty::Never {
                        diverges = true;
                    }
                }
            }
        }
        match &b.tail {
            Some(e) => {
                let t = self.check_expr(e, expected)?;
                Ok(if diverges && self.subst.shallow(&t) == Ty::Unit { Ty::Never } else { t })
            }
            None => Ok(if diverges { Ty::Never } else { Ty::Unit }),
        }
    }

    // ---------------------------------------------------------------- patterns

    fn resolve_variant(&self, path: &[String], span: Span) -> CResult<(String, usize)> {
        let (en, vn) = match path.len() {
            1 => match IMPORTED_VARIANTS.iter().find(|(v, _)| *v == path[0]) {
                Some((_, e)) => (e.to_string(), path[0].clone()),
                None => return Err(Diag::new(format!("cannot find variant `{}` in this scope", path[0]), span).note("qualify it, like `Enum::Variant`")),
            },
            2 => {
                let en = if path[0] == "Self" {
                    match &self.self_ty {
                        Some(Ty::Adt(n, _)) => n.clone(),
                        _ => return Err(Diag::new("`Self` is not an enum here", span)),
                    }
                } else {
                    path[0].clone()
                };
                (en, path[1].clone())
            }
            _ => return Err(Diag::new("paths with more than two segments are not supported", span)),
        };
        let Some(def) = self.enums.get(&en) else { return Err(Diag::new(format!("cannot find enum `{}`", en), span)) };
        match def.variants.iter().position(|v| v.name == vn) {
            Some(i) => Ok((en, i)),
            None => {
                let mut d = Diag::new(format!("no variant named `{}` in enum `{}`", vn, en), span);
                if let Some(s) = similar(&vn, def.variants.iter().map(|v| v.name.clone())) {
                    d = d.note(format!("a variant with a similar name exists: `{}`", s));
                }
                Err(d)
            }
        }
    }

    fn enum_inst(&mut self, en: &str) -> (Ty, HashMap<String, Ty>) {
        let gens = self.enums[en].generics.clone();
        let map = self.instantiate(&gens);
        let args = gens.iter().map(|g| map[g].clone()).collect();
        (Ty::Adt(en.to_string(), args), map)
    }

    fn check_pat(&mut self, p: &Pat, ty: &Ty, binds: &mut Vec<(String, Ty, bool)>) -> CResult<()> {
        self.info.pat_ty[p.id] = ty.clone();
        self.touched_pats.push(p.id);
        match &p.kind {
            PatKind::Wild => Ok(()),
            PatKind::Bind(name, m) => {
                if let Some((_, en)) = IMPORTED_VARIANTS.iter().find(|(v, _)| v == name) {
                    if self.lookup(name).is_none() {
                        // A bare `None` is a unit variant.
                        let (en2, vi) = self.resolve_variant(&[name.clone()], p.span)?;
                        debug_assert_eq!(&en2, en);
                        if !matches!(self.enums[&en2].variants[vi].kind, VKind::Unit) {
                            return Err(Diag::new(format!("`{}` is a tuple variant; write `{}(..)`", name, name), p.span));
                        }
                        let (et, _) = self.enum_inst(&en2);
                        self.coerce(p.span, &et, ty).map_err(|_| self.mismatch(p.span, &et, ty))?;
                        self.info.pat_res.insert(p.id, PatRes::Variant { enum_name: en2, variant: name.clone() });
                        return Ok(());
                    }
                }
                if binds.iter().any(|(n, _, _)| n == name) {
                    return Err(Diag::new(format!("identifier `{}` is bound more than once in the same pattern", name), p.span));
                }
                binds.push((name.clone(), ty.clone(), *m));
                Ok(())
            }
            PatKind::Int(_) | PatKind::Range(..) => self.coerce(p.span, &Ty::Int, ty).map_err(|_| self.mismatch(p.span, &Ty::Int, ty)),
            PatKind::Str(_) => self.coerce(p.span, &Ty::Str, ty).map_err(|_| self.mismatch(p.span, &Ty::Str, ty)),
            PatKind::Bool(_) => self.coerce(p.span, &Ty::Bool, ty).map_err(|_| self.mismatch(p.span, &Ty::Bool, ty)),
            PatKind::Tuple(ps) => {
                let elems: Vec<Ty> = (0..ps.len()).map(|_| self.fresh()).collect();
                let tt = if ps.is_empty() { Ty::Unit } else { Ty::Tuple(elems.clone()) };
                if !self.subst.unify(&tt, ty) {
                    return Err(Diag::new(format!("mismatched types: expected `{}`, found a tuple pattern", self.show(ty)), p.span));
                }
                for (sp, et) in ps.iter().zip(elems) {
                    self.check_pat(sp, &et, binds)?;
                }
                Ok(())
            }
            PatKind::Variant(path, ps) => {
                let (en, vi) = self.resolve_variant(path, p.span)?;
                let (et, map) = self.enum_inst(&en);
                if !self.subst.unify(&et, ty) {
                    return Err(Diag::new(format!("mismatched types: expected `{}`, found enum `{}`", self.show(ty), en), p.span));
                }
                let vname = self.enums[&en].variants[vi].name.clone();
                let fields: Vec<Ty> = match &self.enums[&en].variants[vi].kind {
                    VKind::Unit => vec![],
                    VKind::Tuple(ts) => ts.iter().map(|t| subst_params(t, &map)).collect(),
                    VKind::Struct(_) => return Err(Diag::new(format!("`{}` has named fields; write `{}::{} {{ .. }}`", vname, en, vname), p.span)),
                };
                if ps.len() != fields.len() {
                    return Err(Diag::new(format!("variant `{}` has {} field(s) but the pattern has {}", vname, fields.len(), ps.len()), p.span));
                }
                self.info.pat_res.insert(p.id, PatRes::Variant { enum_name: en, variant: vname });
                for (sp, ft) in ps.iter().zip(fields) {
                    self.check_pat(sp, &ft, binds)?;
                }
                Ok(())
            }
            PatKind::Struct(path, fs) => {
                let (fields, res): (Vec<(String, Ty)>, PatRes) = if path.len() == 1 && self.structs.contains_key(&path[0]) {
                    let name = path[0].clone();
                    let gens = self.structs[&name].generics.clone();
                    let map = self.instantiate(&gens);
                    let st = Ty::Adt(name.clone(), gens.iter().map(|g| map[g].clone()).collect());
                    if !self.subst.unify(&st, ty) {
                        return Err(self.mismatch(p.span, &st, ty));
                    }
                    (self.structs[&name].fields.iter().map(|(n, t)| (n.clone(), subst_params(t, &map))).collect(), PatRes::Struct { name })
                } else {
                    let (en, vi) = self.resolve_variant(path, p.span)?;
                    let (et, map) = self.enum_inst(&en);
                    if !self.subst.unify(&et, ty) {
                        return Err(self.mismatch(p.span, &et, ty));
                    }
                    let v = &self.enums[&en].variants[vi];
                    match &v.kind {
                        VKind::Struct(fl) => (fl.iter().map(|(n, t)| (n.clone(), subst_params(t, &map))).collect(), PatRes::Variant { enum_name: en.clone(), variant: v.name.clone() }),
                        _ => return Err(Diag::new(format!("variant `{}` has no named fields", v.name), p.span)),
                    }
                };
                for (fname, sp) in fs {
                    match fields.iter().find(|(n, _)| n == fname) {
                        Some((_, ft)) => self.check_pat(sp, &ft.clone(), binds)?,
                        None => return Err(Diag::new(format!("no field named `{}`", fname), sp.span)),
                    }
                }
                self.info.pat_res.insert(p.id, res);
                Ok(())
            }
            PatKind::Or(alts) => {
                for a in alts {
                    let mut sub = Vec::new();
                    self.check_pat(a, ty, &mut sub)?;
                    if !sub.is_empty() {
                        return Err(Diag::new("or-patterns cannot bind variables yet", a.span).note("split into separate arms"));
                    }
                }
                Ok(())
            }
        }
    }

    // ---------------------------------------------------------------- expressions

    fn check_expr(&mut self, e: &Expr, expected: Option<&Ty>) -> CResult<Ty> {
        let t = self.check_expr_kind(e, expected)?;
        self.record(e, &t);
        Ok(t)
    }

    fn check_args(&mut self, params: &[Ty], args: &[Expr], span: Span, what: &str) -> CResult<()> {
        if params.len() != args.len() {
            return Err(Diag::new(format!("{} takes {} argument(s) but {} were given", what, params.len(), args.len()), span));
        }
        for (a, p) in args.iter().zip(params) {
            let hint = self.subst.apply(p);
            let t = self.check_expr(a, Some(&hint))?;
            self.coerce(a.span, &t, p)?;
        }
        Ok(())
    }

    fn lookup_fn_value(&mut self, segs: &[String], span: Span) -> CResult<Callee> {
        if segs.len() == 1 {
            let name = &segs[0];
            if let Some(l) = self.lookup(name) {
                return Ok(Callee::Expr(l.ty.clone()));
            }
            if let Some(sig) = self.fns.get(&if self.fns.contains_key(name) { name.clone() } else { mangle(name) }).cloned() {
                let map = self.instantiate(&sig.generics);
                let params = sig.params.iter().map(|t| subst_params(t, &map)).collect();
                let ret = subst_params(&sig.ret, &map);
                return Ok(Callee::Fn { lua: sig.lua.clone(), params, ret });
            }
            if let Some((_, en)) = IMPORTED_VARIANTS.iter().find(|(v, _)| v == name) {
                let (en2, vi) = self.resolve_variant(&[name.clone()], span)?;
                debug_assert_eq!(&en2, en);
                return self.variant_callee(&en2, vi);
            }
            if let Some((t, lua)) = self.consts.get(name).cloned() {
                let _ = lua;
                return Ok(Callee::Expr(t));
            }
            if self.failed_fns.contains(name) {
                let mut d = Diag::new("", span);
                d.silent = true;
                return Err(d);
            }
            let mut d = Diag::new(format!("cannot find function or value `{}` in this scope", name), span);
            let mut cands: Vec<String> = self.scopes.iter().flat_map(|s| s.keys().cloned()).collect();
            cands.extend(self.fns.values().filter(|s| s.src == 0).map(|s| s.decl.name.clone()));
            if let Some(s) = similar(name, cands.into_iter()) {
                d = d.note(format!("a similarly named item exists: `{}`", s));
            }
            return Err(d);
        }
        if segs.len() == 2 {
            let tyname = if segs[0] == "Self" {
                match &self.self_ty {
                    Some(t) => head_of(t).unwrap_or_default(),
                    None => return Err(Diag::new("`Self` is only available inside `impl` blocks", span)),
                }
            } else {
                prim_name(&segs[0]).and_then(|t| head_of(&t)).unwrap_or_else(|| segs[0].clone())
            };
            if self.enums.contains_key(&tyname) {
                if let Some(vi) = self.enums[&tyname].variants.iter().position(|v| v.name == segs[1]) {
                    return self.variant_callee(&tyname, vi);
                }
            }
            let list = self.methods.get(&(tyname.clone(), segs[1].clone())).cloned();
            if let Some(list) = list {
                let sig = list[0].clone();
                let map = self.instantiate(&sig.generics);
                let params = sig.params.iter().map(|t| subst_params(t, &map)).collect();
                let ret = subst_params(&sig.ret, &map);
                return Ok(Callee::Fn { lua: sig.lua.clone(), params, ret });
            }
            let known = self.type_arity.contains_key(&tyname) || prim_name(&tyname).is_some();
            if !known {
                return Err(Diag::new(format!("cannot find type `{}` in this scope", tyname), span));
            }
            let mut d = Diag::new(format!("no function or variant named `{}` found for `{}`", segs[1], tyname), span);
            let mut cands: Vec<String> = self.methods.keys().filter(|(h, _)| *h == tyname).map(|(_, n)| n.clone()).collect();
            if let Some(en) = self.enums.get(&tyname) {
                cands.extend(en.variants.iter().map(|v| v.name.clone()));
            }
            if let Some(s) = similar(&segs[1], cands.into_iter()) {
                d = d.note(format!("a similarly named item exists: `{}`", s));
            }
            return Err(d);
        }
        Err(Diag::new("paths with more than two segments are not supported", span))
    }

    fn variant_callee(&mut self, en: &str, vi: usize) -> CResult<Callee> {
        let (et, map) = self.enum_inst(en);
        let v = &self.enums[en].variants[vi];
        let vname = v.name.clone();
        match &v.kind {
            VKind::Tuple(ts) => {
                let fields = ts.iter().map(|t| subst_params(t, &map)).collect();
                Ok(Callee::Variant { enum_name: en.to_string(), variant: vname, fields, result: et })
            }
            VKind::Unit => Ok(Callee::Variant { enum_name: en.to_string(), variant: vname, fields: vec![], result: et }),
            VKind::Struct(_) => Err(Diag::new(format!("`{}::{}` has named fields; write `{}::{} {{ .. }}`", en, vname, en, vname), Span::default())),
        }
    }

    fn arith_pending(&mut self, ty: &Ty, span: Span, allow_str: bool, op: &'static str) {
        self.pend(ty, span, PendingKind::Numeric { allow_str, op });
    }

    fn check_expr_kind(&mut self, e: &Expr, expected: Option<&Ty>) -> CResult<Ty> {
        match &e.kind {
            ExprKind::Int(_) => Ok(Ty::Int),
            ExprKind::Float(_) => Ok(Ty::Float),
            ExprKind::Str(_) => Ok(Ty::Str),
            ExprKind::Bool(_) => Ok(Ty::Bool),
            ExprKind::Unit => Ok(Ty::Unit),
            ExprKind::Ident(_) | ExprKind::Path(_) => {
                let segs: Vec<String> = match &e.kind {
                    ExprKind::Ident(n) => vec![n.clone()],
                    ExprKind::Path(p) => p.clone(),
                    _ => unreachable!(),
                };
                match self.lookup_fn_value(&segs, e.span)? {
                    Callee::Expr(t) => {
                        if segs.len() == 1 && self.lookup(&segs[0]).is_some() {
                            self.info.res.insert(e.id, Res::Local);
                        } else {
                            let lua = self.consts[&segs[0]].1.clone();
                            self.info.res.insert(e.id, Res::Const(lua));
                        }
                        Ok(t)
                    }
                    Callee::Fn { lua, params, ret } => {
                        self.info.res.insert(e.id, Res::Fn(lua));
                        Ok(Ty::Fn(params, Box::new(ret)))
                    }
                    Callee::Variant { enum_name, variant, fields, result } => {
                        if !fields.is_empty() {
                            return Err(Diag::new(format!("`{}` is a tuple variant; call it like `{}(..)`", variant, variant), e.span).note("variant constructors can't be used as function values yet; use a closure"));
                        }
                        self.info.res.insert(e.id, Res::UnitVariant { enum_name, variant });
                        Ok(result)
                    }
                }
            }
            ExprKind::Unary(op, x) => {
                let t = self.check_expr(x, None)?;
                match op {
                    UnOp::Neg => {
                        self.arith_pending(&t, e.span, false, "-");
                        Ok(t)
                    }
                    UnOp::Not => {
                        self.coerce(x.span, &t, &Ty::Bool)?;
                        Ok(Ty::Bool)
                    }
                    UnOp::Deref => Ok(t),
                }
            }
            ExprKind::Ref(m, x) => {
                let t = self.check_expr(x, expected)?;
                if *m {
                    self.place_mut_check(x, "borrow")?;
                    self.pend(&t, e.span, PendingKind::NoMutPrim);
                }
                Ok(t)
            }
            ExprKind::Binary(op, l, r) => self.check_binary(e, *op, l, r),
            ExprKind::Assign(l, r) => {
                self.check_assign_target(l)?;
                let lt = self.check_expr(l, None)?;
                self.place_mut_check(l, "assign to")?;
                let rt = self.check_expr(r, Some(&lt))?;
                self.coerce(r.span, &rt, &lt)?;
                Ok(Ty::Unit)
            }
            ExprKind::CompoundAssign(op, l, r) => {
                self.check_assign_target(l)?;
                let lt = self.check_expr(l, None)?;
                self.place_mut_check(l, "assign to")?;
                let rt = self.check_expr(r, Some(&lt))?;
                self.coerce(r.span, &rt, &lt)?;
                let name = match op {
                    BinOp::Add => "+=",
                    BinOp::Sub => "-=",
                    BinOp::Mul => "*=",
                    BinOp::Div => "/=",
                    _ => "%=",
                };
                self.arith_pending(&lt, e.span, *op == BinOp::Add, name);
                Ok(Ty::Unit)
            }
            ExprKind::Call(callee, args) => self.check_call(e, callee, args),
            ExprKind::MethodCall(recv, name, args) => self.check_method_call(e, recv, name, args),
            ExprKind::Field(b, name) => {
                let bt = self.check_expr(b, None)?;
                let bt = self.subst.shallow(&bt);
                match &bt {
                    Ty::Adt(sn, targs) if self.structs.contains_key(sn) => {
                        let def = &self.structs[sn];
                        let map: HashMap<String, Ty> = def.generics.iter().cloned().zip(targs.iter().cloned()).collect();
                        match def.fields.iter().find(|(n, _)| n == name) {
                            Some((_, t)) => Ok(subst_params(t, &map)),
                            None => {
                                let mut d = Diag::new(format!("no field `{}` on type `{}`", name, self.show(&bt)), e.span);
                                if let Some(s) = similar(name, def.fields.iter().map(|(n, _)| n.clone())) {
                                    d = d.note(format!("a field with a similar name exists: `{}`", s));
                                }
                                Err(d)
                            }
                        }
                    }
                    Ty::Var(_) => Err(Diag::new("type annotations needed: the type of this value must be known to access a field", b.span)),
                    _ => Err(Diag::new(format!("no field `{}` on type `{}`", name, self.show(&bt)), e.span)),
                }
            }
            ExprKind::TupleField(b, i) => {
                let bt = self.check_expr(b, None)?;
                match self.subst.shallow(&bt) {
                    Ty::Tuple(ts) if *i < ts.len() => Ok(ts[*i].clone()),
                    Ty::Var(_) => Err(Diag::new("type annotations needed: the type of this value must be known", b.span)),
                    other => Err(Diag::new(format!("no field `{}` on type `{}`", i, self.show(&other)), e.span)),
                }
            }
            ExprKind::Index(b, i) => {
                let bt = self.check_expr(b, None)?;
                let it = self.check_expr(i, None)?;
                match self.subst.shallow(&bt) {
                    Ty::Adt(n, args) if n == "Vec" => {
                        self.coerce(i.span, &it, &Ty::Int)?;
                        Ok(args[0].clone())
                    }
                    Ty::Adt(n, args) if n == "HashMap" => {
                        self.coerce(i.span, &it, &args[0])?;
                        Ok(args[1].clone())
                    }
                    Ty::Var(_) => Err(Diag::new("type annotations needed: the type of this value must be known to index it", b.span)),
                    other => Err(Diag::new(format!("cannot index into a value of type `{}`", self.show(&other)), e.span)),
                }
            }
            ExprKind::Cast(x, te) => {
                let to = self.conv(te)?;
                let from = self.check_expr(x, None)?;
                let ok = match (self.subst.shallow(&from), &to) {
                    (Ty::Int, Ty::Int) | (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int) | (Ty::Float, Ty::Float) | (Ty::Bool, Ty::Int) => true,
                    (Ty::Var(_), Ty::Int) | (Ty::Var(_), Ty::Float) => {
                        return Err(Diag::new("type annotations needed before this cast", x.span));
                    }
                    _ => false,
                };
                if !ok {
                    return Err(Diag::new(format!("cannot cast `{}` as `{}`", self.show(&from), self.show(&to)), e.span));
                }
                Ok(to)
            }
            ExprKind::Try(x) => {
                let t = self.check_expr(x, None)?;
                let ret = match self.rets.last() {
                    Some(r) => r.clone(),
                    None => return Err(Diag::new("`?` can only be used inside a function", e.span)),
                };
                match self.subst.shallow(&t) {
                    Ty::Adt(n, args) if n == "Result" => {
                        let target = Ty::adt("Result", vec![self.fresh(), args[1].clone()]);
                        if !self.subst.unify(&ret, &target) {
                            return Err(Diag::new(format!("`?` on a `Result` needs the function to return `Result<_, {}>`, but it returns `{}`", self.show(&args[1]), self.show(&ret)), e.span));
                        }
                        Ok(args[0].clone())
                    }
                    Ty::Adt(n, args) if n == "Option" => {
                        let target = Ty::adt("Option", vec![self.fresh()]);
                        if !self.subst.unify(&ret, &target) {
                            return Err(Diag::new(format!("`?` on an `Option` needs the function to return `Option<_>`, but it returns `{}`", self.show(&ret)), e.span));
                        }
                        Ok(args[0].clone())
                    }
                    other => Err(Diag::new(format!("`?` can only be applied to `Result` or `Option`, found `{}`", self.show(&other)), e.span)),
                }
            }
            ExprKind::If(c, then, els) => {
                let ct = self.check_expr(c, Some(&Ty::Bool))?;
                self.coerce(c.span, &ct, &Ty::Bool)?;
                let tt = self.check_block(then, expected)?;
                match els {
                    Some(el) => {
                        let et = self.check_expr(el, expected)?;
                        self.join(e.span, &tt, &et, "`if` and `else` branches")
                    }
                    None => {
                        if !self.subst.unify(&tt, &Ty::Unit) {
                            return Err(Diag::new(format!("`if` without `else` must have type `()`, but its block has type `{}`", self.show(&tt)), then.tail.as_ref().map(|t| t.span).unwrap_or(then.span)).note("add an `else` branch"));
                        }
                        Ok(Ty::Unit)
                    }
                }
            }
            ExprKind::Match(scrut, arms) => {
                let st = self.check_expr(scrut, None)?;
                let mut result: Option<Ty> = None;
                for arm in arms {
                    self.scopes.push(HashMap::new());
                    let r = (|| {
                        let mut binds = Vec::new();
                        self.check_pat(&arm.pat, &st, &mut binds)?;
                        for (n, t, m) in binds {
                            self.declare_local(&n, t, m);
                        }
                        if let Some(g) = &arm.guard {
                            let gt = self.check_expr(g, Some(&Ty::Bool))?;
                            self.coerce(g.span, &gt, &Ty::Bool)?;
                        }
                        self.check_expr(&arm.body, expected.or(result.as_ref()))
                    })();
                    self.scopes.pop();
                    let bt = r?;
                    result = Some(match result {
                        None => bt,
                        Some(prev) => self.join(arm.body.span, &prev, &bt, "`match` arms")?,
                    });
                }
                let pats: Vec<Pat> = arms.iter().filter(|a| a.guard.is_none()).map(|a| a.pat.clone()).collect();
                self.pending_matches.push(PendingMatch { span: scrut.span, pats, what: "`match`" });
                Ok(result.unwrap_or(Ty::Never))
            }
            ExprKind::Block(b) => self.check_block(b, expected),
            ExprKind::While(c, body) => {
                let ct = self.check_expr(c, Some(&Ty::Bool))?;
                self.coerce(c.span, &ct, &Ty::Bool)?;
                self.loops.push(false);
                let r = self.check_block(body, None);
                self.loops.pop();
                r?;
                Ok(Ty::Unit)
            }
            ExprKind::Loop(body) => {
                self.loops.push(false);
                let r = self.check_block(body, None);
                let had_break = self.loops.pop().unwrap();
                r?;
                Ok(if had_break { Ty::Unit } else { Ty::Never })
            }
            ExprKind::For(pat, iter, body) => {
                let it = self.check_expr(iter, None)?;
                let elem = match self.subst.shallow(&it) {
                    Ty::Adt(n, a) if n == "Range" || n == "Vec" => a[0].clone(),
                    Ty::Adt(n, a) if n == "HashMap" => Ty::Tuple(vec![a[0].clone(), a[1].clone()]),
                    Ty::Var(_) => return Err(Diag::new("type annotations needed: cannot tell what this loop iterates over", iter.span)),
                    other => return Err(Diag::new(format!("`{}` is not iterable", self.show(&other)), iter.span).note("iterate over a range (`0..n`), a `Vec`, or a `HashMap`")),
                };
                self.scopes.push(HashMap::new());
                let r = (|| {
                    let mut binds = Vec::new();
                    self.check_pat(pat, &elem, &mut binds)?;
                    self.pending_matches.push(PendingMatch { span: pat.span, pats: vec![pat.clone()], what: "`for`" });
                    for (n, t, m) in binds {
                        self.declare_local(&n, t, m);
                    }
                    self.loops.push(false);
                    let r = self.check_block(body, None);
                    self.loops.pop();
                    r
                })();
                self.scopes.pop();
                r?;
                Ok(Ty::Unit)
            }
            ExprKind::Break => match self.loops.last_mut() {
                Some(b) => {
                    *b = true;
                    Ok(Ty::Never)
                }
                None => Err(Diag::new("`break` outside of a loop", e.span)),
            },
            ExprKind::Continue => {
                if self.loops.is_empty() {
                    return Err(Diag::new("`continue` outside of a loop", e.span));
                }
                Ok(Ty::Never)
            }
            ExprKind::Return(v) => {
                let Some(ret) = self.rets.last().cloned() else { return Err(Diag::new("`return` outside of a function", e.span)) };
                match v {
                    Some(x) => {
                        let t = self.check_expr(x, Some(&ret))?;
                        self.coerce(x.span, &t, &ret)?;
                    }
                    None => {
                        if !self.subst.unify(&ret, &Ty::Unit) {
                            return Err(Diag::new(format!("`return;` in a function that returns `{}`", self.show(&ret)), e.span));
                        }
                    }
                }
                Ok(Ty::Never)
            }
            ExprKind::Closure(params, ret, body) => {
                let exp_fn = expected.map(|t| self.subst.shallow(t));
                let (exp_ps, exp_ret) = match exp_fn {
                    Some(Ty::Fn(ps, r)) if ps.len() == params.len() => (Some(ps), Some(*r)),
                    _ => (None, None),
                };
                let mut ptys = Vec::new();
                for (i, (_, ann)) in params.iter().enumerate() {
                    let t = match ann {
                        Some(te) => {
                            let t = self.conv(te)?;
                            if let Some(ps) = &exp_ps {
                                self.coerce(e.span, &t, &ps[i])?;
                            }
                            t
                        }
                        None => match &exp_ps {
                            Some(ps) => ps[i].clone(),
                            None => self.fresh(),
                        },
                    };
                    ptys.push(t);
                }
                let rt = match ret {
                    Some(te) => self.conv(te)?,
                    None => exp_ret.unwrap_or_else(|| self.subst.fresh()),
                };
                self.scopes.push(HashMap::new());
                let saved_loops = std::mem::take(&mut self.loops);
                self.rets.push(rt.clone());
                let r = (|| {
                    for ((p, _), t) in params.iter().zip(&ptys) {
                        let mut binds = Vec::new();
                        self.check_pat(p, t, &mut binds)?;
                        self.pending_matches.push(PendingMatch { span: p.span, pats: vec![p.clone()], what: "closure parameter" });
                        for (n, bt, m) in binds {
                            self.declare_local(&n, bt, m);
                        }
                    }
                    let bt = self.check_expr(body, Some(&rt))?;
                    self.coerce(body.span, &bt, &rt)
                })();
                self.rets.pop();
                self.loops = saved_loops;
                self.scopes.pop();
                r?;
                Ok(Ty::Fn(ptys, Box::new(rt)))
            }
            ExprKind::StructLit(name, fields) => {
                if self.structs.get(name).map_or(false, |d| d.opaque) {
                    return Err(Diag::new(format!("`{}` is a host type; it can only be created by calling an `extern fn`", name), e.span));
                }
                let Some(def) = self.structs.get(name) else {
                    if self.enums.contains_key(name) {
                        return Err(Diag::new(format!("`{}` is an enum; name a variant, like `{}::Variant {{ .. }}`", name, name), e.span));
                    }
                    let mut d = Diag::new(format!("cannot find struct `{}` in this scope", name), e.span);
                    if let Some(s) = similar(name, self.structs.keys().cloned()) {
                        d = d.note(format!("a struct with a similar name exists: `{}`", s));
                    }
                    return Err(d);
                };
                let gens = def.generics.clone();
                let flist: Vec<(String, Ty)> = def.fields.clone();
                let map = self.instantiate(&gens);
                let st = Ty::Adt(name.clone(), gens.iter().map(|g| map[g].clone()).collect());
                self.check_fields(e.span, name, &flist, &map, fields)?;
                Ok(st)
            }
            ExprKind::VariantLit(path, fields) => {
                let (en, vi) = self.resolve_variant(path, e.span)?;
                let (et, map) = self.enum_inst(&en);
                let v = &self.enums[&en].variants[vi];
                let vname = v.name.clone();
                let flist = match &v.kind {
                    VKind::Struct(fl) => fl.clone(),
                    _ => return Err(Diag::new(format!("variant `{}::{}` has no named fields", en, vname), e.span)),
                };
                self.check_fields(e.span, &format!("{}::{}", en, vname), &flist, &map, fields)?;
                self.info.res.insert(e.id, Res::Ctor { enum_name: en, variant: vname });
                Ok(et)
            }
            ExprKind::Tuple(items) => {
                let exp = expected.map(|t| self.subst.shallow(t));
                let mut ts = Vec::new();
                for (i, x) in items.iter().enumerate() {
                    let hint = match &exp {
                        Some(Ty::Tuple(es)) if es.len() == items.len() => Some(es[i].clone()),
                        _ => None,
                    };
                    ts.push(self.check_expr(x, hint.as_ref())?);
                }
                Ok(Ty::Tuple(ts))
            }
            ExprKind::Array(items) => {
                let elem = match expected.map(|t| self.subst.shallow(t)) {
                    Some(Ty::Adt(n, a)) if n == "Vec" => a[0].clone(),
                    _ => self.fresh(),
                };
                for x in items {
                    let t = self.check_expr(x, Some(&elem))?;
                    self.coerce(x.span, &t, &elem)?;
                }
                Ok(Ty::adt("Vec", vec![elem]))
            }
            ExprKind::Range(lo, hi, _) => {
                let (Some(lo), Some(hi)) = (lo, hi) else { return Err(Diag::new("open-ended ranges are only supported in patterns", e.span)) };
                for x in [lo, hi] {
                    let t = self.check_expr(x, Some(&Ty::Int))?;
                    self.coerce(x.span, &t, &Ty::Int)?;
                }
                Ok(Ty::adt("Range", vec![Ty::Int]))
            }
            ExprKind::Macro(name, pieces, args) => {
                let mut tys = Vec::new();
                for a in args {
                    tys.push(self.check_expr(a, None)?);
                }
                for p in pieces {
                    if let FmtPiece::Arg(i, spec) = p {
                        let kind = match spec {
                            FmtSpec::Display => PendingKind::Display,
                            FmtSpec::Debug => PendingKind::Debug,
                            FmtSpec::Prec(_) => PendingKind::Prec,
                        };
                        self.pend(&tys[*i], args[*i].span, kind);
                    }
                }
                Ok(match name.as_str() {
                    "format" => Ty::Str,
                    "panic" | "unreachable" | "todo" => Ty::Never,
                    _ => Ty::Unit,
                })
            }
            ExprKind::Builtin(name, args) => match name.as_str() {
                "vec_repeat" => {
                    let t = self.check_expr(&args[0], None)?;
                    let n = self.check_expr(&args[1], Some(&Ty::Int))?;
                    self.coerce(args[1].span, &n, &Ty::Int)?;
                    Ok(Ty::adt("Vec", vec![t]))
                }
                "assert" => {
                    if args.is_empty() || args.len() > 2 {
                        return Err(Diag::new("`assert!` takes a condition and an optional message", e.span));
                    }
                    let t = self.check_expr(&args[0], Some(&Ty::Bool))?;
                    self.coerce(args[0].span, &t, &Ty::Bool)?;
                    if let Some(m) = args.get(1) {
                        let mt = self.check_expr(m, Some(&Ty::Str))?;
                        self.coerce(m.span, &mt, &Ty::Str)?;
                    }
                    Ok(Ty::Unit)
                }
                _ => {
                    if args.len() != 2 {
                        return Err(Diag::new(format!("`{}!` takes two arguments", name), e.span));
                    }
                    let a = self.check_expr(&args[0], None)?;
                    let b = self.check_expr(&args[1], Some(&a))?;
                    self.coerce(args[1].span, &b, &a)?;
                    self.pend(&a, args[0].span, PendingKind::NotFn);
                    self.pend(&a, args[0].span, PendingKind::Debug);
                    Ok(Ty::Unit)
                }
            },
        }
    }

    fn check_fields(&mut self, span: Span, what: &str, decl: &[(String, Ty)], map: &HashMap<String, Ty>, given: &[(String, Expr)]) -> CResult<()> {
        let mut seen = HashSet::new();
        for (fname, fexpr) in given {
            if !seen.insert(fname.clone()) {
                return Err(Diag::new(format!("field `{}` is specified more than once", fname), fexpr.span));
            }
            let Some((_, ft)) = decl.iter().find(|(n, _)| n == fname) else {
                let mut d = Diag::new(format!("`{}` has no field named `{}`", what, fname), fexpr.span);
                if let Some(s) = similar(fname, decl.iter().map(|(n, _)| n.clone())) {
                    d = d.note(format!("a field with a similar name exists: `{}`", s));
                }
                return Err(d);
            };
            let ft = subst_params(ft, map);
            let t = self.check_expr(fexpr, Some(&ft))?;
            self.coerce(fexpr.span, &t, &ft)?;
        }
        let missing: Vec<&str> = decl.iter().filter(|(n, _)| !seen.contains(n)).map(|(n, _)| n.as_str()).collect();
        if !missing.is_empty() {
            return Err(Diag::new(format!("missing field(s) in initializer of `{}`: {}", what, missing.iter().map(|m| format!("`{}`", m)).collect::<Vec<_>>().join(", ")), span));
        }
        Ok(())
    }

    fn check_assign_target(&mut self, l: &Expr) -> CResult<()> {
        match &l.kind {
            ExprKind::Ident(_) | ExprKind::Field(..) | ExprKind::TupleField(..) => Ok(()),
            ExprKind::Index(b, _) => {
                let bt = self.check_expr(b, None)?;
                if matches!(self.subst.shallow(&bt), Ty::Adt(ref n, _) if n == "HashMap") {
                    return Err(Diag::new("cannot assign through a `HashMap` index; use `insert`", l.span));
                }
                Ok(())
            }
            ExprKind::Unary(UnOp::Deref, inner) => self.check_assign_target(inner),
            _ => Err(Diag::new("invalid left-hand side of assignment", l.span)),
        }
    }

    fn check_binary(&mut self, e: &Expr, op: BinOp, l: &Expr, r: &Expr) -> CResult<Ty> {
        match op {
            BinOp::And | BinOp::Or => {
                let lt = self.check_expr(l, Some(&Ty::Bool))?;
                self.coerce(l.span, &lt, &Ty::Bool)?;
                let rt = self.check_expr(r, Some(&Ty::Bool))?;
                self.coerce(r.span, &rt, &Ty::Bool)?;
                Ok(Ty::Bool)
            }
            _ => {
                let lt = self.check_expr(l, None)?;
                let rt = self.check_expr(r, Some(&lt))?;
                if !self.subst.unify(&lt, &rt) {
                    let sym = match op {
                        BinOp::Add => "+",
                        BinOp::Sub => "-",
                        BinOp::Mul => "*",
                        BinOp::Div => "/",
                        BinOp::Rem => "%",
                        BinOp::Eq => "==",
                        BinOp::Ne => "!=",
                        BinOp::Lt => "<",
                        BinOp::Le => "<=",
                        BinOp::Gt => ">",
                        _ => ">=",
                    };
                    let mut d = Diag::new(format!("mismatched types: cannot apply `{}` to `{}` and `{}`", sym, self.show(&lt), self.show(&rt)), e.span);
                    let (a, b) = (self.subst.shallow(&lt), self.subst.shallow(&rt));
                    if (a == Ty::Int && b == Ty::Float) || (a == Ty::Float && b == Ty::Int) {
                        d = d.note("convert explicitly with `as float` or `as int`");
                    }
                    return Err(d);
                }
                match op {
                    BinOp::Add => {
                        self.arith_pending(&lt, e.span, true, "+");
                        Ok(lt)
                    }
                    BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                        self.arith_pending(&lt, e.span, false, match op {
                            BinOp::Sub => "-",
                            BinOp::Mul => "*",
                            BinOp::Div => "/",
                            _ => "%",
                        });
                        Ok(lt)
                    }
                    BinOp::Eq | BinOp::Ne => {
                        self.pend(&lt, e.span, PendingKind::NotFn);
                        Ok(Ty::Bool)
                    }
                    _ => {
                        self.arith_pending(&lt, e.span, true, "<");
                        Ok(Ty::Bool)
                    }
                }
            }
        }
    }

    fn check_call(&mut self, e: &Expr, callee: &Expr, args: &[Expr]) -> CResult<Ty> {
        let segs: Option<Vec<String>> = match &callee.kind {
            ExprKind::Ident(n) => Some(vec![n.clone()]),
            ExprKind::Path(p) => Some(p.clone()),
            _ => None,
        };
        if let Some(segs) = segs {
            match self.lookup_fn_value(&segs, callee.span).map_err(|mut d| {
                d.span = callee.span;
                d
            })? {
                Callee::Fn { lua, params, ret } => {
                    let what = format!("function `{}`", segs.join("::"));
                    self.check_args(&params, args, e.span, &what)?;
                    self.info.res.insert(callee.id, Res::Fn(lua));
                    self.record(callee, &Ty::Fn(params, Box::new(ret.clone())));
                    return Ok(ret);
                }
                Callee::Variant { enum_name, variant, fields, result } => {
                    let is_unit = matches!(self.enums[&enum_name].variants.iter().find(|v| v.name == variant).map(|v| &v.kind), Some(VKind::Unit));
                    if is_unit {
                        return Err(Diag::new(format!("`{}` is a unit variant; it takes no arguments", variant), e.span));
                    }
                    let what = format!("variant `{}`", variant);
                    self.check_args(&fields, args, e.span, &what)?;
                    self.info.res.insert(callee.id, Res::Ctor { enum_name, variant });
                    self.record(callee, &Ty::Fn(fields, Box::new(result.clone())));
                    return Ok(result);
                }
                Callee::Expr(t) => {
                    self.info.res.insert(callee.id, if segs.len() == 1 && self.lookup(&segs[0]).is_some() { Res::Local } else { Res::Const(segs[0].clone()) });
                    self.record(callee, &t);
                    return self.call_value(e, t, args);
                }
            }
        }
        let ct = self.check_expr(callee, None)?;
        self.call_value(e, ct, args)
    }

    fn call_value(&mut self, e: &Expr, ct: Ty, args: &[Expr]) -> CResult<Ty> {
        match self.subst.shallow(&ct) {
            Ty::Fn(ps, r) => {
                self.check_args(&ps, args, e.span, "this function")?;
                Ok(*r)
            }
            Ty::Var(_) => {
                let ps: Vec<Ty> = args.iter().map(|_| self.subst.fresh()).collect();
                let r = self.fresh();
                self.subst.unify(&ct, &Ty::Fn(ps.clone(), Box::new(r.clone())));
                self.check_args(&ps, args, e.span, "this function")?;
                Ok(r)
            }
            other => Err(Diag::new(format!("expected a function, found `{}`", self.show(&other)), e.span)),
        }
    }

    fn check_method_call(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr]) -> CResult<Ty> {
        let rt = self.check_expr(recv, None)?;
        let rt = self.subst.shallow(&rt);
        if let Ty::Var(_) = rt {
            return Err(Diag::new(format!("type annotations needed: cannot call `.{}()` on a value whose type isn't known yet", name), recv.span).note("annotate the variable, e.g. `let v: Vec<int> = ...`"));
        }
        if name == "clone" && args.is_empty() {
            self.info.res.insert(e.id, Res::Clone);
            return Ok(rt);
        }
        let Some(head) = head_of(&rt) else {
            let what = if matches!(rt, Ty::Param(_)) { " (trait bounds are not supported yet, so generic values only support `clone`, `==` and passing around)" } else { "" };
            return Err(Diag::new(format!("no method named `{}` found for type `{}`{}", name, self.show(&rt), what), e.span));
        };
        let list = self.methods.get(&(head.clone(), name.to_string())).cloned().unwrap_or_default();
        for sig in &list {
            if !sig.has_self {
                continue;
            }
            let map = self.instantiate(&sig.generics);
            let params: Vec<Ty> = sig.params.iter().map(|t| subst_params(t, &map)).collect();
            if !self.subst.try_unify(&params[0], &rt) {
                continue;
            }
            if sig.self_kind == Some(SelfKind::RefMut) {
                self.place_mut_check(recv, "borrow")?;
                if sig.assign && !matches!(recv.kind, ExprKind::Ident(_) | ExprKind::Field(..) | ExprKind::TupleField(..) | ExprKind::Index(..)) {
                    return Err(Diag::new(format!("`.{}()` modifies a value that isn't a variable or field, so the change would be lost", name), e.span));
                }
            }
            let ret = subst_params(&sig.ret, &map);
            let what = format!("method `{}`", name);
            self.check_args(&params[1..], args, e.span, &what)?;
            self.info.res.insert(e.id, Res::Method { lua: sig.lua.clone(), assign: sig.assign });
            return Ok(ret);
        }
        let mut d = Diag::new(format!("no method named `{}` found for type `{}`", name, self.show(&rt)), e.span);
        let cands: Vec<String> = self.methods.keys().filter(|(h, _)| *h == head).map(|(_, n)| n.clone()).collect();
        if !list.is_empty() {
            d = d.note("a method with that name exists, but not for this type");
        } else if let Some(s) = similar(name, cands.into_iter()) {
            d = d.note(format!("a method with a similar name exists: `{}`", s));
        }
        Err(d)
    }

    // ---------------------------------------------------------------- end-of-function checks

    fn enum_shapes(&self) -> EnumShapes {
        self.enums
            .iter()
            .map(|(n, d)| {
                let vs = d
                    .variants
                    .iter()
                    .map(|v| {
                        let a = match &v.kind {
                            VKind::Unit => 0,
                            VKind::Tuple(t) => t.len(),
                            VKind::Struct(f) => f.len(),
                        };
                        (v.name.clone(), a)
                    })
                    .collect();
                (n.clone(), vs)
            })
            .collect()
    }

    fn variant_arity(&self, en: &str, vn: &str) -> usize {
        match self.enums[en].variants.iter().find(|v| v.name == vn).map(|v| &v.kind) {
            Some(VKind::Tuple(t)) => t.len(),
            Some(VKind::Struct(f)) => f.len(),
            _ => 0,
        }
    }

    fn to_dpat(&self, p: &Pat) -> DPat {
        match &p.kind {
            PatKind::Wild => DPat::Wild,
            PatKind::Bind(..) => match self.info.pat_res.get(&p.id) {
                Some(PatRes::Variant { enum_name, variant }) => DPat::Ctor(Ctor::Variant { enum_name: enum_name.clone(), name: variant.clone(), arity: 0 }, vec![]),
                _ => DPat::Wild,
            },
            PatKind::Int(n) => DPat::Ctor(Ctor::Lit(format!("i{}", n)), vec![]),
            PatKind::Str(s) => DPat::Ctor(Ctor::Lit(format!("s{}", s)), vec![]),
            PatKind::Range(a, b, i) => DPat::Ctor(Ctor::Lit(format!("r{}..{}{}", a, b, i)), vec![]),
            PatKind::Bool(b) => DPat::Ctor(Ctor::Bool(*b), vec![]),
            PatKind::Tuple(ps) => DPat::Ctor(Ctor::Tuple(ps.len()), ps.iter().map(|x| self.to_dpat(x)).collect()),
            PatKind::Or(alts) => DPat::Or(alts.iter().map(|x| self.to_dpat(x)).collect()),
            PatKind::Variant(_, ps) => match self.info.pat_res.get(&p.id) {
                Some(PatRes::Variant { enum_name, variant }) => DPat::Ctor(Ctor::Variant { enum_name: enum_name.clone(), name: variant.clone(), arity: ps.len() }, ps.iter().map(|x| self.to_dpat(x)).collect()),
                _ => DPat::Wild,
            },
            PatKind::Struct(_, fs) => match self.info.pat_res.get(&p.id) {
                Some(PatRes::Variant { enum_name, variant }) => {
                    let order: Vec<String> = match self.enums[enum_name].variants.iter().find(|v| &v.name == variant).map(|v| &v.kind) {
                        Some(VKind::Struct(fl)) => fl.iter().map(|(n, _)| n.clone()).collect(),
                        _ => vec![],
                    };
                    let subs = order.iter().map(|n| fs.iter().find(|(f, _)| f == n).map(|(_, sp)| self.to_dpat(sp)).unwrap_or(DPat::Wild)).collect();
                    DPat::Ctor(Ctor::Variant { enum_name: enum_name.clone(), name: variant.clone(), arity: order.len() }, subs)
                }
                Some(PatRes::Struct { name }) => {
                    let order: Vec<String> = self.structs[name].fields.iter().map(|(n, _)| n.clone()).collect();
                    let subs = order.iter().map(|n| fs.iter().find(|(f, _)| f == n).map(|(_, sp)| self.to_dpat(sp)).unwrap_or(DPat::Wild)).collect();
                    DPat::Ctor(Ctor::Struct(name.clone(), order.len()), subs)
                }
                None => DPat::Wild,
            },
        }
    }

    fn run_pending(&mut self) -> CResult<()> {
        let pend = std::mem::take(&mut self.pending);
        for p in pend {
            let t = self.subst.apply(&p.ty);
            if matches!(t, Ty::Var(_)) {
                continue; // reported below as "type annotations needed"
            }
            match p.kind {
                PendingKind::Numeric { allow_str, op } => {
                    let ok = matches!(t, Ty::Int | Ty::Float) || (allow_str && t == Ty::Str);
                    if !ok {
                        return Err(Diag::new(format!("cannot apply `{}` to type `{}`", op, self.show(&t)), p.span));
                    }
                }
                PendingKind::Display => {
                    if !t.is_prim() {
                        return Err(Diag::new(format!("`{}` cannot be formatted with `{{}}`", self.show(&t)), p.span).note("use `{:?}` to print it for debugging"));
                    }
                }
                PendingKind::Prec => {
                    if !matches!(t, Ty::Int | Ty::Float) {
                        return Err(Diag::new(format!("`{{:.N}}` needs a number, found `{}`", self.show(&t)), p.span));
                    }
                }
                PendingKind::Debug | PendingKind::NotFn => {
                    if contains_fn(&t) {
                        return Err(Diag::new(format!("functions can't be compared or printed (type `{}`)", self.show(&t)), p.span));
                    }
                }
                PendingKind::NoMutPrim => {
                    if t.is_prim() || matches!(t, Ty::Param(_)) {
                        return Err(Diag::new(format!("`&mut` to a `{}` is not supported: it is passed by value in Luau", self.show(&t)), p.span).note("return the new value, or put it in a struct"));
                    }
                }
            }
        }
        let shapes = self.enum_shapes();
        let matches_ = std::mem::take(&mut self.pending_matches);
        for m in matches_ {
            let rows: Vec<Vec<DPat>> = m.pats.iter().map(|p| vec![self.to_dpat(p)]).collect();
            if let Some(w) = exhaust::missing(&rows, 1, &shapes) {
                return Err(if m.what == "`match`" {
                    Diag::new(format!("non-exhaustive `match`: `{}` not covered", w[0]), m.span).note("add an arm for it, or a wildcard `_ => ..` arm")
                } else {
                    Diag::new(format!("refutable pattern in {}: `{}` not covered", m.what, w[0]), m.span).note("use `match` or `if let` for patterns that can fail")
                });
            }
        }
        // Types that were never determined.
        let touched = std::mem::take(&mut self.touched);
        for id in touched {
            let t = self.info.expr_ty[id].clone();
            if self.subst.has_var(&t) && self.subst.shallow(&t) != Ty::Never && !matches!(self.subst.shallow(&t), Ty::Fn(..)) {
                let sp = self.info.expr_span[id];
                return Err(Diag::new(format!("type annotations needed: cannot infer the type `{}`", self.show(&t)), sp).note("add a type annotation, like `let v: Vec<int> = Vec::new();`"));
            }
        }
        let touched_pats = std::mem::take(&mut self.touched_pats);
        for id in touched_pats {
            let t = self.info.pat_ty[id].clone();
            if self.subst.has_var(&t) && self.subst.shallow(&t) != Ty::Never {
                return Err(Diag::new(format!("type annotations needed: cannot infer the type `{}`", self.show(&t)), Span::default()));
            }
        }
        Ok(())
    }

    /// Resolve every recorded type and validate HashMap keys.
    pub fn finish(&mut self) {
        for i in 0..self.info.expr_ty.len() {
            let t = self.subst.apply(&self.info.expr_ty[i]);
            if let Ty::Adt(n, a) = &t {
                if n == "HashMap" && !matches!(a[0], Ty::Int | Ty::Str | Ty::Bool | Ty::Var(_) | Ty::Param(_)) {
                    let sp = self.info.expr_span[i];
                    self.errors.push((0, Diag::new(format!("`HashMap` keys must be `int`, `str` or `bool`, found `{}`", self.show(&a[0])), sp)));
                    break;
                }
            }
            self.info.expr_ty[i] = t;
        }
        for i in 0..self.info.pat_ty.len() {
            self.info.pat_ty[i] = self.subst.apply(&self.info.pat_ty[i]);
        }
    }
}

fn contains_fn(t: &Ty) -> bool {
    match t {
        Ty::Fn(..) => true,
        Ty::Tuple(ts) => ts.iter().any(contains_fn),
        Ty::Adt(_, a) => a.iter().any(contains_fn),
        _ => false,
    }
}

fn inst_with(s: &mut Subst, t: &Ty, generics: &[String]) -> Ty {
    let map: HashMap<String, Ty> = generics.iter().map(|g| (g.clone(), s.fresh())).collect();
    subst_params(t, &map)
}
