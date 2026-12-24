#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub line: usize,
    pub col: usize,
    pub offset: usize,
}

impl Span {
    pub fn zero() -> Self {
        Self {
            line: 1,
            col: 1,
            offset: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum InterpSegment {
    Text(String),
    Expr { src: String, span: Span },
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Literals & Identifiers
    Ident(String),
    IntLit(i64, bool), // (value, is_long_suffix)
    DoubleLit(f64),
    FloatLit(f32),
    CharLit(char),
    StringLit(String),
    InterpString(Vec<InterpSegment>),

    // Keywords
    Var,
    Const,
    Bool,
    Byte,
    Char,
    Int,
    Long,
    Float,
    Double,
    StringKw,
    Void,
    Ptr,
    True,
    False,
    Null,
    If,
    Else,
    While,
    For,
    Foreach,
    In,
    Switch,
    Case,
    Default,
    Break,
    Continue,
    Return,
    Struct,
    Class,
    Enum,
    New,
    This,
    Using,
    Extern,
    Export,
    Public,
    Private,
    Static,
    Unsafe,
    Sizeof,
    As,

    // Operators & Punctuation
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Eq,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Amp,
    AmpAmp,
    Pipe,
    PipePipe,
    Caret,
    Tilde,
    Bang,
    LtLt,
    GtGt,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    PlusPlus,
    MinusMinus,
    FatArrow, // =>
    Question,
    Colon,
    Semi,
    Comma,
    Dot,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,

    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub newline_before: bool,
}

impl Token {
    pub fn is_eof(&self) -> bool {
        matches!(self.kind, TokenKind::Eof)
    }
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub message: String,
    pub span: Span,
}

impl Diagnostic {
    pub fn new(message: impl Into<String>, span: Span) -> Self {
        Self {
            message: message.into(),
            span,
        }
    }

    pub fn format_with_source(&self, filename: &str, source: &str) -> String {
        let mut out = format!(
            "error[{}:{}:{}]: {}\n",
            filename, self.span.line, self.span.col, self.message
        );
        if let Some(line_str) = source.lines().nth(self.span.line.saturating_sub(1)) {
            let line_num = self.span.line.to_string();
            let pad = " ".repeat(line_num.len());
            out.push_str(&format!("  {} |\n", pad));
            out.push_str(&format!("  {} | {}\n", line_num, line_str));
            let caret_pad = " ".repeat(self.span.col.saturating_sub(1));
            out.push_str(&format!("  {} | {}^\n", pad, caret_pad));
        }
        out
    }
}
