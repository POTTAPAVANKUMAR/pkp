use crate::token::Span;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Void,
    Bool,
    Byte,
    Char,
    Int,
    Long,
    Float,
    Double,
    String,
    Array(Box<Type>),
    Ptr(Box<Type>),
    Struct(String),
    Enum(String),
    FuncRef(String), // direct reference to a named function (for UI callbacks)
    Null,
    Unknown,
}

impl Type {
    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            Type::Byte | Type::Char | Type::Int | Type::Long | Type::Float | Type::Double
        )
    }

    pub fn is_integer(&self) -> bool {
        matches!(self, Type::Byte | Type::Char | Type::Int | Type::Long)
    }

    #[allow(dead_code)]
    pub fn is_float(&self) -> bool {
        matches!(self, Type::Float | Type::Double)
    }

    pub fn display_name(&self) -> String {
        match self {
            Type::Void => "void".to_string(),
            Type::Bool => "bool".to_string(),
            Type::Byte => "byte".to_string(),
            Type::Char => "char".to_string(),
            Type::Int => "int".to_string(),
            Type::Long => "long".to_string(),
            Type::Float => "float".to_string(),
            Type::Double => "double".to_string(),
            Type::String => "string".to_string(),
            Type::Array(inner) => format!("{}[]", inner.display_name()),
            Type::Ptr(inner) => format!("ptr<{}>", inner.display_name()),
            Type::Struct(name) => name.clone(),
            Type::Enum(name) => name.clone(),
            Type::FuncRef(name) => format!("fn({})", name),
            Type::Null => "null".to_string(),
            Type::Unknown => "var".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum TypeExpr {
    Named(String),
    Array(Box<TypeExpr>),
    Ptr(Box<TypeExpr>),
    Var,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub usings: Vec<String>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub enum Item {
    Struct(StructDecl),
    Enum(EnumDecl),
    Extern(ExternDecl),
    Func(FuncDecl),
    Global(VarDecl),
    Stmt(Stmt),
}

#[derive(Debug, Clone)]
pub struct FieldDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name: String,
    pub is_class: bool,
    pub fields: Vec<FieldDecl>,
    pub methods: Vec<FuncDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name: String,
    pub variants: Vec<(String, Option<i64>)>,
    #[allow(dead_code)]
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ExternDecl {
    pub name: String,
    pub params: Vec<Param>,
    pub ret_ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FuncDecl {
    pub name: String,
    pub params: Vec<Param>,
    pub ret_ty: TypeExpr,
    pub body: Vec<Stmt>,
    pub is_export: bool,
    pub is_static: bool,
    #[allow(dead_code)]
    pub owner_struct: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VarDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub init: Option<Expr>,
    #[allow(dead_code)]
    pub is_const: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct SwitchCase {
    pub value: Expr,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    VarDecl(VarDecl),
    Expr(Expr),
    Block(Vec<Stmt>),
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        else_body: Option<Vec<Stmt>>,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Vec<Stmt>,
    },
    Foreach {
        item_name: String,
        item_ty: TypeExpr,
        iterable: Expr,
        body: Vec<Stmt>,
    },
    Switch {
        expr: Expr,
        cases: Vec<SwitchCase>,
        default: Option<Vec<Stmt>>,
    },
    Return(Option<Expr>),
    Break,
    Continue,
    Unsafe(Vec<Stmt>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
    AddrOf,
    Deref,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ModAssign,
}

#[derive(Debug, Clone)]
pub enum InterpItem {
    Text(String),
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
    pub resolved_ty: Type,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self {
            kind,
            span,
            resolved_ty: Type::Unknown,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    IntLit(i64, bool),
    DoubleLit(f64),
    FloatLit(f32),
    BoolLit(bool),
    CharLit(char),
    StringLit(String),
    InterpString(Vec<InterpItem>),
    NullLit,
    Ident(String),
    This,
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    PreIncDec {
        is_inc: bool,
        target: Box<Expr>,
    },
    PostIncDec {
        is_inc: bool,
        target: Box<Expr>,
    },
    Assign {
        target: Box<Expr>,
        op: AssignOp,
        value: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Cast {
        ty: TypeExpr,
        expr: Box<Expr>,
    },
    SizeOf(TypeExpr),
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Field {
        target: Box<Expr>,
        name: String,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    ArrayLit(Vec<Expr>),
    NewArray {
        elem_ty: TypeExpr,
        len: Box<Expr>,
    },
    NewStruct {
        name: String,
        fields: Vec<(String, Expr)>,
        args: Vec<Expr>,
    },
}
