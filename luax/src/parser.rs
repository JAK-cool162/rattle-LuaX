//! Recursive-descent parser.
use crate::ast::*;
use crate::diag::{Diag, Span};
use crate::lexer::{Tok, Token};

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    next_id: usize,
    no_struct: bool,
}

type PResult<T> = Result<T, Diag>;

const KEYWORDS: &[&str] = &[
    "fn", "let", "mut", "if", "else", "match", "while", "loop", "for", "in", "return", "break", "continue", "struct",
    "enum", "impl", "pub", "const", "as", "true", "false", "extern", "use", "mod", "trait", "static", "type", "where",
];

impl Parser {
    pub fn new(toks: Vec<Token>) -> Parser {
        Parser { toks, pos: 0, next_id: 0, no_struct: false }
    }
    pub fn node_count(&self) -> usize {
        self.next_id
    }
    pub fn with_start_id(mut self, id: usize) -> Parser {
        self.next_id = id;
        self
    }

    fn id(&mut self) -> Id {
        self.next_id += 1;
        self.next_id - 1
    }
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)].tok
    }
    fn span(&self) -> Span {
        self.toks[self.pos].span
    }
    fn prev_span(&self) -> Span {
        self.toks[self.pos.saturating_sub(1)].span
    }
    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn is_p(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::P(q) if *q == p)
    }
    fn is_kw(&self, k: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s == k)
    }
    fn eat_p(&mut self, p: &str) -> bool {
        if self.is_p(p) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn eat_kw(&mut self, k: &str) -> bool {
        if self.is_kw(k) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn describe(&self) -> String {
        match self.peek() {
            Tok::Ident(s) => format!("`{}`", s),
            Tok::Int(n) => format!("`{}`", n),
            Tok::Float(f) => format!("`{}`", f),
            Tok::Str(_) => "a string literal".into(),
            Tok::P(p) => format!("`{}`", p),
            Tok::Eof => "end of file".into(),
        }
    }
    fn err<T>(&self, what: &str) -> PResult<T> {
        Err(Diag::new(format!("expected {}, found {}", what, self.describe()), self.span()))
    }
    fn expect_p(&mut self, p: &str) -> PResult<Span> {
        if self.is_p(p) {
            Ok(self.bump().span)
        } else {
            self.err(&format!("`{}`", p))
        }
    }
    fn expect_kw(&mut self, k: &str) -> PResult<()> {
        if self.eat_kw(k) {
            Ok(())
        } else {
            self.err(&format!("`{}`", k))
        }
    }
    fn ident(&mut self) -> PResult<(String, Span)> {
        match self.peek().clone() {
            Tok::Ident(s) if !KEYWORDS.contains(&s.as_str()) => {
                let sp = self.bump().span;
                Ok((s, sp))
            }
            _ => self.err("an identifier"),
        }
    }

    // ---- items ----

    pub fn program(&mut self) -> PResult<Program> {
        let mut items = Vec::new();
        while *self.peek() != Tok::Eof {
            items.push(self.item()?);
        }
        Ok(Program { items })
    }

    fn generics(&mut self) -> PResult<Vec<String>> {
        let mut g = Vec::new();
        if self.eat_p("<") {
            while !self.is_p(">") {
                g.push(self.ident()?.0);
                if self.is_p(":") {
                    return Err(Diag::new("trait bounds are not supported yet", self.span()));
                }
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p(">")?;
        }
        Ok(g)
    }

    fn attrs(&mut self) -> PResult<(bool, Option<String>, bool)> {
        let (mut assign, mut lua, mut nilable) = (false, None, false);
        while self.is_p("#") {
            self.bump();
            self.expect_p("[")?;
            let (name, nsp) = self.ident()?;
            match name.as_str() {
                "assign" => assign = true,
                "nilable" => nilable = true,
                "lua" => {
                    self.expect_p("=")?;
                    match self.peek().clone() {
                        Tok::Str(t) => {
                            self.bump();
                            lua = Some(t);
                        }
                        _ => return self.err("a string template, like `#[lua = \"$0:Destroy()\"]`"),
                    }
                }
                "derive" => {
                    // Accepted and ignored: equality, clone and debug printing are built in.
                    if self.eat_p("(") {
                        let mut depth = 1;
                        while depth > 0 {
                            if *self.peek() == Tok::Eof {
                                return self.err("`)`");
                            }
                            if self.is_p("(") {
                                depth += 1;
                            }
                            if self.is_p(")") {
                                depth -= 1;
                            }
                            self.bump();
                        }
                    }
                }
                _ => return Err(Diag::new(format!("unknown attribute `{}`", name), nsp)),
            }
            self.expect_p("]")?;
        }
        Ok((assign, lua, nilable))
    }

    fn item(&mut self) -> PResult<Item> {
        let (assign, lua, nilable) = self.attrs()?;
        let is_pub = self.eat_kw("pub");
        let span = self.span();
        if matches!(self.peek(), Tok::Ident(k) if k == "extern") && matches!(self.peek_at(1), Tok::Ident(t) if t == "type") {
            self.bump();
            self.bump();
            let (name, _) = self.ident()?;
            let generics = self.generics()?;
            self.expect_p(";")?;
            return Ok(Item::Struct(StructDecl { name, generics, opaque: true, fields: vec![], is_pub, span }));
        }
        if self.is_kw("extern") || self.is_kw("fn") {
            let ext = self.eat_kw("extern");
            let mut f = self.fn_decl(ext)?;
            f.is_pub = is_pub;
            f.assign = assign;
            f.lua_template = lua;
            f.nilable = nilable;
            return Ok(Item::Fn(f));
        }
        if self.eat_kw("struct") {
            let (name, _) = self.ident()?;
            let generics = self.generics()?;
            self.expect_p("{")?;
            let mut fields = Vec::new();
            while !self.is_p("}") {
                self.eat_kw("pub");
                let (f, _) = self.ident()?;
                self.expect_p(":")?;
                fields.push((f, self.ty()?));
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p("}")?;
            return Ok(Item::Struct(StructDecl { name, generics, opaque: false, fields, is_pub, span }));
        }
        if self.eat_kw("enum") {
            let (name, _) = self.ident()?;
            let generics = self.generics()?;
            self.expect_p("{")?;
            let mut variants = Vec::new();
            while !self.is_p("}") {
                let (vn, vsp) = self.ident()?;
                let kind = if self.eat_p("(") {
                    let mut tys = Vec::new();
                    while !self.is_p(")") {
                        tys.push(self.ty()?);
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    self.expect_p(")")?;
                    VariantKind::Tuple(tys)
                } else if self.eat_p("{") {
                    let mut fs = Vec::new();
                    while !self.is_p("}") {
                        let (f, _) = self.ident()?;
                        self.expect_p(":")?;
                        fs.push((f, self.ty()?));
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    self.expect_p("}")?;
                    VariantKind::Struct(fs)
                } else {
                    VariantKind::Unit
                };
                variants.push(Variant { name: vn, kind, span: vsp });
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p("}")?;
            return Ok(Item::Enum(EnumDecl { name, generics, variants, is_pub, span }));
        }
        if self.eat_kw("impl") {
            let generics = self.generics()?;
            let self_ty = self.ty()?;
            if self.is_kw("for") {
                return Err(Diag::new("traits are not supported yet (only inherent `impl Type { .. }` blocks)", self.span()));
            }
            self.expect_p("{")?;
            let mut fns = Vec::new();
            while !self.is_p("}") {
                let (assign, lua, nilable) = self.attrs()?;
                let is_pub = self.eat_kw("pub");
                let ext = self.eat_kw("extern");
                let mut f = self.fn_decl(ext)?;
                f.is_pub = is_pub;
                f.assign = assign;
                f.lua_template = lua;
                f.nilable = nilable;
                fns.push(f);
            }
            self.expect_p("}")?;
            return Ok(Item::Impl(ImplDecl { generics, self_ty, fns, span }));
        }
        if self.eat_kw("const") {
            let (name, _) = self.ident()?;
            self.expect_p(":")?;
            let ty = self.ty()?;
            self.expect_p("=")?;
            let value = self.expr()?;
            self.expect_p(";")?;
            return Ok(Item::Const(ConstDecl { name, ty, value, is_pub, span }));
        }
        for k in ["use", "mod", "trait", "static", "type"] {
            if self.is_kw(k) {
                return Err(Diag::new(format!("`{}` is not supported yet", k), self.span()));
            }
        }
        self.err("an item (`fn`, `struct`, `enum`, `impl`, `const`)")
    }

    fn fn_decl(&mut self, ext: bool) -> PResult<FnDecl> {
        let span = self.span();
        self.expect_kw("fn")?;
        let (name, _) = self.ident()?;
        let generics = self.generics()?;
        self.expect_p("(")?;
        let mut self_param = None;
        let mut params = Vec::new();
        // self parameter
        {
            let save = self.pos;
            let mut kind = SelfKind::Value;
            let mut mut_self = false;
            if self.eat_p("&") {
                kind = SelfKind::Ref;
                if self.eat_kw("mut") {
                    kind = SelfKind::RefMut;
                }
            } else if self.is_kw("mut") && matches!(self.peek_at(1), Tok::Ident(s) if s == "self") {
                self.bump();
                mut_self = true;
            }
            if self.is_kw("self") {
                self.bump();
                self_param = Some((kind, mut_self));
                if !self.eat_p(",") && !self.is_p(")") {
                    return self.err("`,` or `)`");
                }
            } else {
                self.pos = save;
            }
        }
        while !self.is_p(")") {
            let psp = self.span();
            let mutable = self.eat_kw("mut");
            let (pname, _) = self.ident()?;
            self.expect_p(":")?;
            let ty = self.ty()?;
            params.push(Param { name: pname, mutable, ty, span: psp });
            if !self.eat_p(",") {
                break;
            }
        }
        self.expect_p(")")?;
        let ret = if self.eat_p("->") { Some(self.ty()?) } else { None };
        let body = if ext {
            self.expect_p(";")?;
            None
        } else {
            Some(self.block()?)
        };
        Ok(FnDecl { name, generics, self_param, params, ret, body, is_pub: false, assign: false, lua_template: None, nilable: false, span })
    }

    // ---- types ----

    fn ty(&mut self) -> PResult<TypeExpr> {
        let span = self.span();
        if self.eat_p("&") {
            let m = self.eat_kw("mut");
            let t = self.ty()?;
            return Ok(TypeExpr::Ref(m, Box::new(t), span));
        }
        if self.eat_p("(") {
            let mut ts = Vec::new();
            let mut trailing = false;
            while !self.is_p(")") {
                ts.push(self.ty()?);
                trailing = self.eat_p(",");
                if !trailing {
                    break;
                }
            }
            self.expect_p(")")?;
            if ts.len() == 1 && !trailing {
                return Ok(ts.pop().unwrap());
            }
            return Ok(TypeExpr::Tuple(ts, span));
        }
        if self.is_kw("fn") || self.is_kw("Fn") || self.is_kw("FnMut") {
            self.bump();
            self.expect_p("(")?;
            let mut ps = Vec::new();
            while !self.is_p(")") {
                ps.push(self.ty()?);
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p(")")?;
            let ret = if self.eat_p("->") { self.ty()? } else { TypeExpr::Tuple(vec![], span) };
            return Ok(TypeExpr::Fn(ps, Box::new(ret), span));
        }
        let (name, _) = self.ident()?;
        let mut args = Vec::new();
        if self.eat_p("<") {
            while !self.is_p(">") {
                args.push(self.ty()?);
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p(">")?;
        }
        Ok(TypeExpr::Path(name, args, span))
    }

    // ---- blocks and statements ----

    pub fn block(&mut self) -> PResult<Block> {
        let span = self.expect_p("{")?;
        let saved = self.no_struct;
        self.no_struct = false;
        let mut stmts = Vec::new();
        let mut tail = None;
        while !self.is_p("}") {
            if *self.peek() == Tok::Eof {
                return self.err("`}`");
            }
            if self.eat_p(";") {
                continue;
            }
            if self.is_kw("let") {
                let lsp = self.span();
                self.bump();
                let pat = self.pattern()?;
                let ty = if self.eat_p(":") { Some(self.ty()?) } else { None };
                let init = if self.eat_p("=") { Some(self.expr()?) } else { None };
                if self.is_kw("else") {
                    return Err(Diag::new("`let ... else` is not supported yet; use `match`", self.span()));
                }
                self.expect_p(";")?;
                stmts.push(Stmt::Let { pat, ty, init, span: lsp });
                continue;
            }
            for k in ["fn", "struct", "enum", "impl", "const", "use"] {
                if self.is_kw(k) {
                    return Err(Diag::new("items inside function bodies are not supported yet; move it to the top level", self.span()));
                }
            }
            let e = self.expr_stmt()?;
            if self.eat_p(";") {
                stmts.push(Stmt::Expr(e));
            } else if self.is_p("}") {
                tail = Some(Box::new(e));
            } else if is_block_like(&e) {
                stmts.push(Stmt::Expr(e));
            } else {
                return self.err("`;` or `}`");
            }
        }
        self.expect_p("}")?;
        self.no_struct = saved;
        Ok(Block { stmts, tail, span })
    }

    /// An expression in statement position: a block-like expression ends at its `}`.
    fn expr_stmt(&mut self) -> PResult<Expr> {
        if self.is_kw("if") || self.is_kw("match") || self.is_kw("while") || self.is_kw("loop") || self.is_kw("for") || self.is_p("{") {
            let e = self.primary()?;
            if self.is_p(".") || self.is_p("?") {
                let e = self.postfix(e)?;
                return self.binary_rest(e, 0);
            }
            return Ok(e);
        }
        self.expr()
    }

    // ---- expressions ----

    pub fn expr(&mut self) -> PResult<Expr> {
        self.assignment()
    }

    fn mk(&mut self, span: Span, kind: ExprKind) -> Expr {
        Expr { id: self.id(), span, kind }
    }

    fn assignment(&mut self) -> PResult<Expr> {
        let lhs = self.range()?;
        let span = lhs.span;
        if self.eat_p("=") {
            let rhs = self.assignment()?;
            return Ok(self.mk(span, ExprKind::Assign(Box::new(lhs), Box::new(rhs))));
        }
        for (p, op) in [("+=", BinOp::Add), ("-=", BinOp::Sub), ("*=", BinOp::Mul), ("/=", BinOp::Div), ("%=", BinOp::Rem)] {
            if self.eat_p(p) {
                let rhs = self.assignment()?;
                return Ok(self.mk(span, ExprKind::CompoundAssign(op, Box::new(lhs), Box::new(rhs))));
            }
        }
        Ok(lhs)
    }

    fn range(&mut self) -> PResult<Expr> {
        let span = self.span();
        if self.is_p("..") || self.is_p("..=") {
            let incl = self.is_p("..=");
            self.bump();
            let hi = if self.starts_expr() { Some(Box::new(self.binary(0)?)) } else { None };
            return Ok(self.mk(span, ExprKind::Range(None, hi, incl)));
        }
        let lo = self.binary(0)?;
        if self.is_p("..") || self.is_p("..=") {
            let incl = self.is_p("..=");
            self.bump();
            let hi = if self.starts_expr() { Some(Box::new(self.binary(0)?)) } else { None };
            return Ok(self.mk(span, ExprKind::Range(Some(Box::new(lo)), hi, incl)));
        }
        Ok(lo)
    }

    fn starts_expr(&self) -> bool {
        match self.peek() {
            Tok::Int(_) | Tok::Float(_) | Tok::Str(_) => true,
            Tok::Ident(s) => !matches!(s.as_str(), "as" | "in") && !(self.no_struct && false),
            Tok::P(p) => matches!(*p, "(" | "[" | "-" | "!" | "&" | "*" | "|") || (*p == "{" && !self.no_struct),
            Tok::Eof => false,
        }
    }

    fn binop_info(&self) -> Option<(BinOp, u8)> {
        let Tok::P(p) = self.peek() else { return None };
        Some(match *p {
            "||" => (BinOp::Or, 1),
            "&&" => (BinOp::And, 2),
            "==" => (BinOp::Eq, 3),
            "!=" => (BinOp::Ne, 3),
            "<" => (BinOp::Lt, 3),
            "<=" => (BinOp::Le, 3),
            ">" => (BinOp::Gt, 3),
            ">=" => (BinOp::Ge, 3),
            "+" => (BinOp::Add, 4),
            "-" => (BinOp::Sub, 4),
            "*" => (BinOp::Mul, 5),
            "/" => (BinOp::Div, 5),
            "%" => (BinOp::Rem, 5),
            _ => return None,
        })
    }

    fn binary(&mut self, min_prec: u8) -> PResult<Expr> {
        let lhs = self.unary()?;
        self.binary_rest(lhs, min_prec)
    }

    fn binary_rest(&mut self, mut lhs: Expr, min_prec: u8) -> PResult<Expr> {
        loop {
            // `as` binds tighter than any binary operator.
            if self.is_kw("as") {
                self.bump();
                let t = self.ty()?;
                let sp = lhs.span;
                lhs = self.mk(sp, ExprKind::Cast(Box::new(lhs), t));
                continue;
            }
            let Some((op, prec)) = self.binop_info() else { break };
            if prec < min_prec || prec == 0 {
                break;
            }
            self.bump();
            let mut rhs = self.unary()?;
            loop {
                if self.is_kw("as") {
                    self.bump();
                    let t = self.ty()?;
                    let sp = rhs.span;
                    rhs = self.mk(sp, ExprKind::Cast(Box::new(rhs), t));
                    continue;
                }
                match self.binop_info() {
                    Some((_, p2)) if p2 > prec => rhs = self.binary_rest(rhs, p2)?,
                    _ => break,
                }
            }
            if prec == 3 {
                if let Some((_, 3)) = self.binop_info() {
                    return Err(Diag::new("comparison operators cannot be chained", self.span()).note("use `&&` to combine comparisons"));
                }
            }
            let sp = lhs.span;
            lhs = self.mk(sp, ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)));
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> PResult<Expr> {
        let span = self.span();
        if self.eat_p("-") {
            let e = self.unary()?;
            // Fold negative literals so `-5` is a literal pattern/constant.
            if let ExprKind::Int(n) = e.kind {
                return Ok(self.mk(span, ExprKind::Int(-n)));
            }
            if let ExprKind::Float(f) = e.kind {
                return Ok(self.mk(span, ExprKind::Float(-f)));
            }
            return Ok(self.mk(span, ExprKind::Unary(UnOp::Neg, Box::new(e))));
        }
        if self.eat_p("!") {
            let e = self.unary()?;
            return Ok(self.mk(span, ExprKind::Unary(UnOp::Not, Box::new(e))));
        }
        if self.eat_p("*") {
            let e = self.unary()?;
            return Ok(self.mk(span, ExprKind::Unary(UnOp::Deref, Box::new(e))));
        }
        if self.is_p("&") || self.is_p("&&") {
            let double = self.is_p("&&");
            self.bump();
            let m = self.eat_kw("mut");
            let e = self.unary()?;
            let inner = self.mk(span, ExprKind::Ref(m, Box::new(e)));
            if double {
                return Ok(self.mk(span, ExprKind::Ref(false, Box::new(inner))));
            }
            return Ok(inner);
        }
        let e = self.primary()?;
        self.postfix(e)
    }

    fn postfix(&mut self, mut e: Expr) -> PResult<Expr> {
        loop {
            let span = e.span;
            if self.eat_p("?") {
                e = self.mk(span, ExprKind::Try(Box::new(e)));
            } else if self.is_p("(") {
                let args = self.args()?;
                e = self.mk(span, ExprKind::Call(Box::new(e), args));
            } else if self.is_p("[") {
                self.bump();
                let saved = self.no_struct;
                self.no_struct = false;
                let i = self.expr()?;
                self.no_struct = saved;
                self.expect_p("]")?;
                e = self.mk(span, ExprKind::Index(Box::new(e), Box::new(i)));
            } else if self.is_p(".") {
                self.bump();
                match self.peek().clone() {
                    Tok::Int(n) => {
                        self.bump();
                        e = self.mk(span, ExprKind::TupleField(Box::new(e), n as usize));
                    }
                    Tok::Ident(name) if !KEYWORDS.contains(&name.as_str()) => {
                        let nsp = self.bump().span;
                        if self.is_p("(") {
                            let args = self.args()?;
                            e = self.mk(nsp, ExprKind::MethodCall(Box::new(e), name, args));
                        } else if self.is_p("::") {
                            return Err(Diag::new("turbofish on methods is not supported; annotate the `let` instead", self.span()));
                        } else {
                            e = self.mk(nsp, ExprKind::Field(Box::new(e), name));
                        }
                    }
                    _ => return self.err("a field or method name"),
                }
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn args(&mut self) -> PResult<Vec<Expr>> {
        self.expect_p("(")?;
        let saved = self.no_struct;
        self.no_struct = false;
        let mut v = Vec::new();
        while !self.is_p(")") {
            v.push(self.expr()?);
            if !self.eat_p(",") {
                break;
            }
        }
        self.expect_p(")")?;
        self.no_struct = saved;
        Ok(v)
    }

    fn cond(&mut self) -> PResult<Expr> {
        let saved = self.no_struct;
        self.no_struct = true;
        let e = self.expr();
        self.no_struct = saved;
        e
    }

    fn primary(&mut self) -> PResult<Expr> {
        let span = self.span();
        match self.peek().clone() {
            Tok::Int(n) => {
                self.bump();
                Ok(self.mk(span, ExprKind::Int(n)))
            }
            Tok::Float(f) => {
                self.bump();
                Ok(self.mk(span, ExprKind::Float(f)))
            }
            Tok::Str(s) => {
                self.bump();
                Ok(self.mk(span, ExprKind::Str(s)))
            }
            Tok::P("(") => {
                self.bump();
                let saved = self.no_struct;
                self.no_struct = false;
                if self.eat_p(")") {
                    self.no_struct = saved;
                    return Ok(self.mk(span, ExprKind::Unit));
                }
                let first = self.expr()?;
                if self.eat_p(")") {
                    self.no_struct = saved;
                    return Ok(first); // parenthesised
                }
                let mut items = vec![first];
                while self.eat_p(",") {
                    if self.is_p(")") {
                        break;
                    }
                    items.push(self.expr()?);
                }
                self.expect_p(")")?;
                self.no_struct = saved;
                Ok(self.mk(span, ExprKind::Tuple(items)))
            }
            Tok::P("[") => {
                self.bump();
                let saved = self.no_struct;
                self.no_struct = false;
                let mut items = Vec::new();
                while !self.is_p("]") {
                    items.push(self.expr()?);
                    if !self.eat_p(",") {
                        break;
                    }
                }
                self.expect_p("]")?;
                self.no_struct = saved;
                Ok(self.mk(span, ExprKind::Array(items)))
            }
            Tok::P("{") => {
                let b = self.block()?;
                Ok(self.mk(span, ExprKind::Block(b)))
            }
            Tok::P("|") | Tok::P("||") => self.closure(),
            Tok::Ident(kw) => match kw.as_str() {
                "true" => {
                    self.bump();
                    Ok(self.mk(span, ExprKind::Bool(true)))
                }
                "false" => {
                    self.bump();
                    Ok(self.mk(span, ExprKind::Bool(false)))
                }
                "if" => self.if_expr(),
                "match" => {
                    self.bump();
                    let scrut = self.cond()?;
                    self.expect_p("{")?;
                    let saved = self.no_struct;
                    self.no_struct = false;
                    let mut arms = Vec::new();
                    while !self.is_p("}") {
                        self.eat_p("|");
                        let pat = self.pattern()?;
                        let guard = if self.eat_kw("if") { Some(self.expr()?) } else { None };
                        self.expect_p("=>")?;
                        let body = self.expr_stmt()?;
                        arms.push(Arm { pat, guard, body });
                        let block_like = is_block_like(arms.last().map(|a| &a.body).unwrap());
                        if !self.eat_p(",") && !self.is_p("}") && !block_like {
                            return self.err("`,` or `}`");
                        }
                    }
                    self.expect_p("}")?;
                    self.no_struct = saved;
                    Ok(self.mk(span, ExprKind::Match(Box::new(scrut), arms)))
                }
                "while" => {
                    self.bump();
                    if self.eat_kw("let") {
                        // while let P = e { body }  =>  loop { match e { P => body, _ => break } }
                        let pat = self.pattern()?;
                        self.expect_p("=")?;
                        let scrut = self.cond()?;
                        let body = self.block()?;
                        let bsp = body.span;
                        let body_e = self.mk(bsp, ExprKind::Block(body));
                        let brk = self.mk(span, ExprKind::Break);
                        let wild = Pat { id: self.id(), span, kind: PatKind::Wild };
                        let m = self.mk(span, ExprKind::Match(Box::new(scrut), vec![Arm { pat, guard: None, body: body_e }, Arm { pat: wild, guard: None, body: brk }]));
                        let lb = Block { stmts: vec![Stmt::Expr(m)], tail: None, span };
                        return Ok(self.mk(span, ExprKind::Loop(lb)));
                    }
                    let c = self.cond()?;
                    let b = self.block()?;
                    Ok(self.mk(span, ExprKind::While(Box::new(c), b)))
                }
                "loop" => {
                    self.bump();
                    let b = self.block()?;
                    Ok(self.mk(span, ExprKind::Loop(b)))
                }
                "for" => {
                    self.bump();
                    let pat = self.pattern()?;
                    self.expect_kw("in")?;
                    let it = self.cond()?;
                    let b = self.block()?;
                    Ok(self.mk(span, ExprKind::For(pat, Box::new(it), b)))
                }
                "break" => {
                    self.bump();
                    if self.starts_expr() && !self.is_p("}") {
                        return Err(Diag::new("`break` with a value is not supported", self.span()));
                    }
                    Ok(self.mk(span, ExprKind::Break))
                }
                "continue" => {
                    self.bump();
                    Ok(self.mk(span, ExprKind::Continue))
                }
                "return" => {
                    self.bump();
                    let v = if self.starts_expr() && !self.is_p("}") && !self.is_p(";") { Some(Box::new(self.expr()?)) } else { None };
                    Ok(self.mk(span, ExprKind::Return(v)))
                }
                k if KEYWORDS.contains(&k) => self.err("an expression"),
                _ => self.path_expr(),
            },
            _ => self.err("an expression"),
        }
    }

    fn if_expr(&mut self) -> PResult<Expr> {
        let span = self.span();
        self.expect_kw("if")?;
        if self.eat_kw("let") {
            // if let P = e { a } else { b }  =>  match e { P => a, _ => b }
            let pat = self.pattern()?;
            self.expect_p("=")?;
            let scrut = self.cond()?;
            let then = self.block()?;
            let tsp = then.span;
            let then_e = self.mk(tsp, ExprKind::Block(then));
            let else_e = if self.eat_kw("else") {
                if self.is_kw("if") {
                    self.if_expr()?
                } else {
                    let b = self.block()?;
                    let bsp = b.span;
                    self.mk(bsp, ExprKind::Block(b))
                }
            } else {
                self.mk(span, ExprKind::Unit)
            };
            let wild = Pat { id: self.id(), span, kind: PatKind::Wild };
            return Ok(self.mk(span, ExprKind::Match(Box::new(scrut), vec![Arm { pat, guard: None, body: then_e }, Arm { pat: wild, guard: None, body: else_e }])));
        }
        let c = self.cond()?;
        let then = self.block()?;
        let els = if self.eat_kw("else") {
            if self.is_kw("if") {
                Some(Box::new(self.if_expr()?))
            } else {
                let b = self.block()?;
                let bsp = b.span;
                Some(Box::new(self.mk(bsp, ExprKind::Block(b))))
            }
        } else {
            None
        };
        Ok(self.mk(span, ExprKind::If(Box::new(c), then, els)))
    }

    fn closure(&mut self) -> PResult<Expr> {
        let span = self.span();
        let mut params = Vec::new();
        if !self.eat_p("||") {
            self.expect_p("|")?;
            while !self.is_p("|") {
                let p = self.pattern_atom()?;
                let t = if self.eat_p(":") { Some(self.ty()?) } else { None };
                params.push((p, t));
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p("|")?;
        }
        let ret = if self.eat_p("->") { Some(self.ty()?) } else { None };
        let body = if ret.is_some() {
            let b = self.block()?;
            let bsp = b.span;
            self.mk(bsp, ExprKind::Block(b))
        } else {
            self.expr()?
        };
        Ok(self.mk(span, ExprKind::Closure(params, ret, Box::new(body))))
    }

    fn path_expr(&mut self) -> PResult<Expr> {
        let span = self.span();
        let (first, _) = self.ident()?;
        // macros
        if self.is_p("!") && matches!(self.peek_at(1), Tok::P("(") | Tok::P("[") | Tok::P("{")) {
            return self.macro_call(first, span);
        }
        let mut segs = vec![first];
        while self.is_p("::") {
            self.bump();
            if self.is_p("<") {
                return Err(Diag::new("turbofish `::<T>` is not supported; annotate the `let` or parameter type instead", self.span()));
            }
            segs.push(self.ident()?.0);
        }
        // struct literals
        if self.is_p("{") && !self.no_struct && self.looks_like_struct_lit() {
            self.bump();
            let mut fields = Vec::new();
            while !self.is_p("}") {
                let (f, fsp) = self.ident()?;
                let value = if self.eat_p(":") {
                    self.expr()?
                } else {
                    // shorthand `Point { x, y }`
                    self.mk(fsp, ExprKind::Ident(f.clone()))
                };
                fields.push((f, value));
                if !self.eat_p(",") {
                    break;
                }
            }
            if self.is_p("..") {
                return Err(Diag::new("struct update syntax `..base` is not supported", self.span()));
            }
            self.expect_p("}")?;
            if segs.len() == 1 {
                return Ok(self.mk(span, ExprKind::StructLit(segs.pop().unwrap(), fields)));
            }
            return Ok(self.mk(span, ExprKind::VariantLit(segs, fields)));
        }
        if segs.len() == 1 {
            Ok(self.mk(span, ExprKind::Ident(segs.pop().unwrap())))
        } else {
            Ok(self.mk(span, ExprKind::Path(segs)))
        }
    }

    fn looks_like_struct_lit(&self) -> bool {
        // `{ }`, `{ ident :`, `{ ident ,`, `{ ident }`
        match (self.peek_at(1), self.peek_at(2)) {
            (Tok::P("}"), _) => true,
            (Tok::Ident(s), Tok::P(":")) | (Tok::Ident(s), Tok::P(",")) | (Tok::Ident(s), Tok::P("}")) => !KEYWORDS.contains(&s.as_str()),
            _ => false,
        }
    }

    fn macro_call(&mut self, name: String, span: Span) -> PResult<Expr> {
        self.expect_p("!")?;
        let close = match self.peek() {
            Tok::P("(") => ")",
            Tok::P("[") => "]",
            _ => "}",
        };
        self.bump();
        let saved = self.no_struct;
        self.no_struct = false;
        let mut args = Vec::new();
        let mut repeat = false;
        while !self.is_p(close) {
            args.push(self.expr()?);
            if name == "vec" && args.len() == 1 && self.eat_p(";") {
                args.push(self.expr()?);
                repeat = true;
                break;
            }
            if !self.eat_p(",") {
                break;
            }
        }
        self.expect_p(close)?;
        self.no_struct = saved;
        match name.as_str() {
            "println" | "print" | "format" | "panic" | "eprintln" | "unreachable" | "todo" => {
                if args.is_empty() {
                    return Ok(self.mk(span, ExprKind::Macro(name, vec![], vec![])));
                }
                let first = args.remove(0);
                let ExprKind::Str(fmt) = &first.kind else {
                    return Err(Diag::new(format!("`{}!` needs a format string literal as its first argument", name), first.span));
                };
                let (pieces, args) = self.parse_format(fmt, args, first.span)?;
                Ok(self.mk(span, ExprKind::Macro(name, pieces, args)))
            }
            "vec" if repeat => Ok(self.mk(span, ExprKind::Builtin("vec_repeat".into(), args))),
            "vec" => Ok(self.mk(span, ExprKind::Array(args))),
            "assert" | "assert_eq" | "assert_ne" => Ok(self.mk(span, ExprKind::Builtin(name, args))),
            _ => Err(Diag::new(format!("unknown macro `{}!`", name), span)),
        }
    }

    fn parse_format(&mut self, fmt: &str, mut args: Vec<Expr>, sp: Span) -> PResult<(Vec<FmtPiece>, Vec<Expr>)> {
        let cs: Vec<char> = fmt.chars().collect();
        let mut pieces = Vec::new();
        let mut lit = String::new();
        let mut next_pos = 0usize;
        let explicit = args.len();
        let mut i = 0;
        while i < cs.len() {
            let c = cs[i];
            if c == '{' {
                if i + 1 < cs.len() && cs[i + 1] == '{' {
                    lit.push('{');
                    i += 2;
                    continue;
                }
                let mut j = i + 1;
                let mut inner = String::new();
                while j < cs.len() && cs[j] != '}' {
                    inner.push(cs[j]);
                    j += 1;
                }
                if j >= cs.len() {
                    return Err(Diag::new("unterminated `{` in format string", sp));
                }
                i = j + 1;
                let (name, spec) = match inner.split_once(':') {
                    Some((n, s)) => (n.to_string(), s.to_string()),
                    None => (inner.clone(), String::new()),
                };
                let spec = match spec.as_str() {
                    "" => FmtSpec::Display,
                    "?" => FmtSpec::Debug,
                    s if s.starts_with('.') && s[1..].chars().all(|c| c.is_ascii_digit()) && s.len() > 1 => FmtSpec::Prec(s[1..].parse().unwrap()),
                    other => return Err(Diag::new(format!("unsupported format spec `{{:{}}}` (supported: {{}}, {{:?}}, {{:.N}})", other), sp)),
                };
                if !lit.is_empty() {
                    pieces.push(FmtPiece::Lit(std::mem::take(&mut lit)));
                }
                let idx = if name.is_empty() {
                    next_pos += 1;
                    next_pos - 1
                } else if name.chars().all(|c| c.is_ascii_digit()) {
                    name.parse().unwrap()
                } else {
                    // inline capture `{name}`
                    let e = self.mk(sp, ExprKind::Ident(name));
                    args.push(e);
                    args.len() - 1
                };
                pieces.push(FmtPiece::Arg(idx, spec));
            } else if c == '}' {
                if i + 1 < cs.len() && cs[i + 1] == '}' {
                    lit.push('}');
                    i += 2;
                    continue;
                }
                return Err(Diag::new("unmatched `}` in format string (use `}}`)", sp));
            } else {
                lit.push(c);
                i += 1;
            }
        }
        if !lit.is_empty() {
            pieces.push(FmtPiece::Lit(lit));
        }
        for p in &pieces {
            if let FmtPiece::Arg(i, _) = p {
                if *i >= args.len() {
                    return Err(Diag::new(format!("format string refers to argument {} but only {} were given", i, explicit), sp));
                }
            }
        }
        if explicit > next_pos && !pieces.iter().any(|p| matches!(p, FmtPiece::Arg(i, _) if *i >= next_pos && *i < explicit)) && next_pos < explicit {
            return Err(Diag::new(format!("{} arguments given but the format string uses only {}", explicit, next_pos), sp));
        }
        Ok((pieces, args))
    }

    // ---- patterns ----

    pub fn pattern(&mut self) -> PResult<Pat> {
        let span = self.span();
        self.eat_p("|");
        let first = self.pattern_atom()?;
        if self.is_p("|") {
            let mut alts = vec![first];
            while self.eat_p("|") {
                alts.push(self.pattern_atom()?);
            }
            return Ok(Pat { id: self.id(), span, kind: PatKind::Or(alts) });
        }
        Ok(first)
    }

    fn pattern_atom(&mut self) -> PResult<Pat> {
        let span = self.span();
        let kind = match self.peek().clone() {
            Tok::Int(n) => {
                self.bump();
                if self.is_p("..=") || self.is_p("..") {
                    let incl = self.is_p("..=");
                    self.bump();
                    let Tok::Int(hi) = self.peek().clone() else { return self.err("an integer") };
                    self.bump();
                    PatKind::Range(n, hi, incl)
                } else {
                    PatKind::Int(n)
                }
            }
            Tok::Str(s) => {
                self.bump();
                PatKind::Str(s)
            }
            Tok::P("-") => {
                self.bump();
                let Tok::Int(n) = self.peek().clone() else { return self.err("an integer") };
                self.bump();
                PatKind::Int(-n)
            }
            Tok::P("&") => {
                self.bump();
                self.eat_kw("mut");
                return self.pattern_atom();
            }
            Tok::P("(") => {
                self.bump();
                let mut ps = Vec::new();
                let mut trailing = false;
                while !self.is_p(")") {
                    ps.push(self.pattern()?);
                    trailing = self.eat_p(",");
                    if !trailing {
                        break;
                    }
                }
                self.expect_p(")")?;
                if ps.len() == 1 && !trailing {
                    return Ok(ps.pop().unwrap());
                }
                PatKind::Tuple(ps)
            }
            Tok::Ident(s) if s == "_" => {
                self.bump();
                PatKind::Wild
            }
            Tok::Ident(s) if s == "true" || s == "false" => {
                self.bump();
                PatKind::Bool(s == "true")
            }
            Tok::Ident(s) if s == "mut" => {
                self.bump();
                let (n, _) = self.ident()?;
                PatKind::Bind(n, true)
            }
            Tok::Ident(s) if s == "ref" => {
                self.bump();
                let m = self.eat_kw("mut");
                let (n, _) = self.ident()?;
                PatKind::Bind(n, m)
            }
            Tok::Ident(_) => {
                let (first, _) = self.ident()?;
                let mut segs = vec![first];
                while self.eat_p("::") {
                    segs.push(self.ident()?.0);
                }
                if self.eat_p("(") {
                    let mut ps = Vec::new();
                    while !self.is_p(")") {
                        ps.push(self.pattern()?);
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    self.expect_p(")")?;
                    PatKind::Variant(segs, ps)
                } else if self.is_p("{") {
                    self.bump();
                    let mut fs = Vec::new();
                    while !self.is_p("}") {
                        if self.eat_p("..") {
                            break;
                        }
                        let fsp = self.span();
                        let m = self.eat_kw("mut");
                        let (f, _) = self.ident()?;
                        let p = if self.eat_p(":") { self.pattern()? } else { Pat { id: self.id(), span: fsp, kind: PatKind::Bind(f.clone(), m) } };
                        fs.push((f, p));
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    self.eat_p("..");
                    self.expect_p("}")?;
                    PatKind::Struct(segs, fs)
                } else if segs.len() == 1 {
                    // A binding, or a unit variant like `None` (decided by the checker).
                    PatKind::Bind(segs.pop().unwrap(), false)
                } else {
                    PatKind::Variant(segs, vec![])
                }
            }
            _ => return self.err("a pattern"),
        };
        Ok(Pat { id: self.id(), span, kind })
    }
}

pub fn is_block_like(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::If(..) | ExprKind::Match(..) | ExprKind::Block(..) | ExprKind::While(..) | ExprKind::Loop(..) | ExprKind::For(..))
}
