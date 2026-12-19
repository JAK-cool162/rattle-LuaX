//! Syntax tree. Every Expr and Pat has a unique id; the checker records its
//! results in side tables indexed by that id.
use crate::diag::Span;

pub type Id = usize;

#[derive(Clone, Debug)]
pub enum TypeExpr {
    /// `Name<Args>`, also primitive names like `int`.
    Path(String, Vec<TypeExpr>, Span),
    Tuple(Vec<TypeExpr>, Span),
    Fn(Vec<TypeExpr>, Box<TypeExpr>, Span),
    /// `&T` / `&mut T`; the flag is `mut`.
    Ref(bool, Box<TypeExpr>, Span),
}

impl TypeExpr {
    pub fn span(&self) -> Span {
        match self {
            TypeExpr::Path(_, _, s) | TypeExpr::Tuple(_, s) | TypeExpr::Fn(_, _, s) | TypeExpr::Ref(_, _, s) => *s,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Program {
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub enum Item {
    Fn(FnDecl),
    Struct(StructDecl),
    Enum(EnumDecl),
    Impl(ImplDecl),
    Const(ConstDecl),
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub mutable: bool,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SelfKind {
    Value,
    Ref,
    RefMut,
}

#[derive(Clone, Debug)]
pub struct FnDecl {
    pub name: String,
    pub generics: Vec<String>,
    pub self_param: Option<(SelfKind, bool)>, // (kind, `mut self`)
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub body: Option<Block>, // None: extern, implemented by the runtime
    pub is_pub: bool,
    /// `#[assign]`: the runtime returns the new value of the receiver.
    pub assign: bool,
    /// `#[lua = "$0:Method($1)"]`: how an `extern fn` is called in Lua.
    pub lua_template: Option<String>,
    /// `#[nilable]`: the Lua call may return nil; the result is an `Option`.
    pub nilable: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct StructDecl {
    pub name: String,
    pub generics: Vec<String>,
    /// `extern type Name;`: a value that only the host (Roblox, Lua) can create.
    pub opaque: bool,
    pub fields: Vec<(String, TypeExpr)>,
    pub is_pub: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum VariantKind {
    Unit,
    Tuple(Vec<TypeExpr>),
    Struct(Vec<(String, TypeExpr)>),
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub name: String,
    pub kind: VariantKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct EnumDecl {
    pub name: String,
    pub generics: Vec<String>,
    pub variants: Vec<Variant>,
    pub is_pub: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct ImplDecl {
    pub generics: Vec<String>,
    pub self_ty: TypeExpr,
    pub fns: Vec<FnDecl>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct ConstDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub is_pub: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Let { pat: Pat, ty: Option<TypeExpr>, init: Option<Expr>, span: Span },
    Expr(Expr),
}

#[derive(Clone, Debug)]
pub struct Arm {
    pub pat: Pat,
    pub guard: Option<Expr>,
    pub body: Expr,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UnOp {
    Neg,
    Not,
    Deref,
}

#[derive(Clone, Debug)]
pub enum FmtPiece {
    Lit(String),
    /// Argument index and spec.
    Arg(usize, FmtSpec),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FmtSpec {
    Display,
    Debug,
    Prec(usize),
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub id: Id,
    pub span: Span,
    pub kind: ExprKind,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Unit,
    Ident(String),
    /// `A::b` or `A::B::c`.
    Path(Vec<String>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Assign(Box<Expr>, Box<Expr>),
    CompoundAssign(BinOp, Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    MethodCall(Box<Expr>, String, Vec<Expr>),
    Field(Box<Expr>, String),
    TupleField(Box<Expr>, usize),
    Index(Box<Expr>, Box<Expr>),
    Cast(Box<Expr>, TypeExpr),
    Try(Box<Expr>),
    Ref(bool, Box<Expr>),
    If(Box<Expr>, Block, Option<Box<Expr>>),
    Match(Box<Expr>, Vec<Arm>),
    Block(Block),
    While(Box<Expr>, Block),
    Loop(Block),
    For(Pat, Box<Expr>, Block),
    Break,
    Continue,
    Return(Option<Box<Expr>>),
    Closure(Vec<(Pat, Option<TypeExpr>)>, Option<TypeExpr>, Box<Expr>),
    StructLit(String, Vec<(String, Expr)>),
    /// `Enum::Variant { a: 1 }`.
    VariantLit(Vec<String>, Vec<(String, Expr)>),
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    Range(Option<Box<Expr>>, Option<Box<Expr>>, bool),
    /// println!, format!, panic!, ... with a parsed format string.
    Macro(String, Vec<FmtPiece>, Vec<Expr>),
    /// vec![..], assert!(cond), assert_eq!(a, b), unreachable!()
    Builtin(String, Vec<Expr>),
}

#[derive(Clone, Debug)]
pub struct Pat {
    pub id: Id,
    pub span: Span,
    pub kind: PatKind,
}

#[derive(Clone, Debug)]
pub enum PatKind {
    Wild,
    Bind(String, bool), // name, mutable
    Int(i64),
    Str(String),
    Bool(bool),
    Range(i64, i64, bool),
    Tuple(Vec<Pat>),
    /// `A::B(p, ..)` or `Some(p)`; a bare unit variant is `Variant(path, [])`.
    Variant(Vec<String>, Vec<Pat>),
    Struct(Vec<String>, Vec<(String, Pat)>),
    Or(Vec<Pat>),
}
