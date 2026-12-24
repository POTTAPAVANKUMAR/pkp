use crate::token::{Diagnostic, InterpSegment, Span, Token, TokenKind};

pub struct Lexer {
    chars: Vec<char>,
    pos: usize,
    line: usize,
    col: usize,
    newline_pending: bool,
}

impl Lexer {
    pub fn new(source: &str) -> Self {
        Self::with_origin(source, Span::zero())
    }

    pub fn with_origin(source: &str, origin: Span) -> Self {
        Self {
            chars: source.chars().collect(),
            pos: 0,
            line: origin.line,
            col: origin.col,
            newline_pending: false,
        }
    }

    pub fn tokenize(mut self) -> Result<Vec<Token>, Diagnostic> {
        let mut tokens = Vec::new();
        loop {
            self.skip_ws_and_comments()?;
            let span = self.span();
            let nl = self.newline_pending;
            self.newline_pending = false;

            let Some(ch) = self.peek() else {
                tokens.push(Token {
                    kind: TokenKind::Eof,
                    span,
                    newline_before: nl,
                });
                break;
            };

            let kind = match ch {
                '$' if self.peek_at(1) == Some('"') => {
                    self.advance(); // $
                    self.advance(); // "
                    self.read_interp_string(span)?
                }
                '"' => {
                    self.advance();
                    TokenKind::StringLit(self.read_string(span)?)
                }
                '\'' => {
                    self.advance();
                    TokenKind::CharLit(self.read_char(span)?)
                }
                c if c.is_ascii_digit() => self.read_number(span)?,
                c if is_ident_start(c) => self.read_ident_or_keyword(),
                '+' => {
                    self.advance();
                    if self.match_ch('+') {
                        TokenKind::PlusPlus
                    } else if self.match_ch('=') {
                        TokenKind::PlusEq
                    } else {
                        TokenKind::Plus
                    }
                }
                '-' => {
                    self.advance();
                    if self.match_ch('-') {
                        TokenKind::MinusMinus
                    } else if self.match_ch('=') {
                        TokenKind::MinusEq
                    } else {
                        TokenKind::Minus
                    }
                }
                '*' => {
                    self.advance();
                    if self.match_ch('=') {
                        TokenKind::StarEq
                    } else {
                        TokenKind::Star
                    }
                }
                '/' => {
                    self.advance();
                    if self.match_ch('=') {
                        TokenKind::SlashEq
                    } else {
                        TokenKind::Slash
                    }
                }
                '%' => {
                    self.advance();
                    if self.match_ch('=') {
                        TokenKind::PercentEq
                    } else {
                        TokenKind::Percent
                    }
                }
                '=' => {
                    self.advance();
                    if self.match_ch('=') {
                        TokenKind::EqEq
                    } else if self.match_ch('>') {
                        TokenKind::FatArrow
                    } else {
                        TokenKind::Eq
                    }
                }
                '!' => {
                    self.advance();
                    if self.match_ch('=') {
                        TokenKind::BangEq
                    } else {
                        TokenKind::Bang
                    }
                }
                '<' => {
                    self.advance();
                    if self.match_ch('<') {
                        TokenKind::LtLt
                    } else if self.match_ch('=') {
                        TokenKind::LtEq
                    } else {
                        TokenKind::Lt
                    }
                }
                '>' => {
                    self.advance();
                    if self.match_ch('>') {
                        TokenKind::GtGt
                    } else if self.match_ch('=') {
                        TokenKind::GtEq
                    } else {
                        TokenKind::Gt
                    }
                }
                '&' => {
                    self.advance();
                    if self.match_ch('&') {
                        TokenKind::AmpAmp
                    } else {
                        TokenKind::Amp
                    }
                }
                '|' => {
                    self.advance();
                    if self.match_ch('|') {
                        TokenKind::PipePipe
                    } else {
                        TokenKind::Pipe
                    }
                }
                '^' => {
                    self.advance();
                    TokenKind::Caret
                }
                '~' => {
                    self.advance();
                    TokenKind::Tilde
                }
                '?' => {
                    self.advance();
                    TokenKind::Question
                }
                ':' => {
                    self.advance();
                    TokenKind::Colon
                }
                ';' => {
                    self.advance();
                    TokenKind::Semi
                }
                ',' => {
                    self.advance();
                    TokenKind::Comma
                }
                '.' => {
                    self.advance();
                    TokenKind::Dot
                }
                '(' => {
                    self.advance();
                    TokenKind::LParen
                }
                ')' => {
                    self.advance();
                    TokenKind::RParen
                }
                '{' => {
                    self.advance();
                    TokenKind::LBrace
                }
                '}' => {
                    self.advance();
                    TokenKind::RBrace
                }
                '[' => {
                    self.advance();
                    TokenKind::LBracket
                }
                ']' => {
                    self.advance();
                    TokenKind::RBracket
                }
                other => {
                    return Err(Diagnostic::new(
                        format!("Unexpected character '{}'", other),
                        span,
                    ));
                }
            };

            tokens.push(Token {
                kind,
                span,
                newline_before: nl,
            });
        }
        Ok(tokens)
    }

    fn span(&self) -> Span {
        Span {
            line: self.line,
            col: self.col,
            offset: self.pos,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, delta: usize) -> Option<char> {
        self.chars.get(self.pos + delta).copied()
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
            self.newline_pending = true;
        } else {
            self.col += 1;
        }
        Some(ch)
    }

    fn match_ch(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn skip_ws_and_comments(&mut self) -> Result<(), Diagnostic> {
        loop {
            match self.peek() {
                Some(' ' | '\t' | '\r' | '\n') => {
                    self.advance();
                }
                Some('/') if self.peek_at(1) == Some('/') => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.advance();
                    }
                }
                Some('/') if self.peek_at(1) == Some('*') => {
                    let start = self.span();
                    self.advance();
                    self.advance();
                    let mut closed = false;
                    while let Some(c) = self.advance() {
                        if c == '*' && self.peek() == Some('/') {
                            self.advance();
                            closed = true;
                            break;
                        }
                    }
                    if !closed {
                        return Err(Diagnostic::new("Unterminated block comment", start));
                    }
                }
                _ => break,
            }
        }
        Ok(())
    }

    fn read_escape(&mut self, start: Span) -> Result<char, Diagnostic> {
        match self.advance() {
            Some('n') => Ok('\n'),
            Some('r') => Ok('\r'),
            Some('t') => Ok('\t'),
            Some('\\') => Ok('\\'),
            Some('"') => Ok('"'),
            Some('\'') => Ok('\''),
            Some('0') => Ok('\0'),
            Some('{') => Ok('{'),
            Some('}') => Ok('}'),
            Some(other) => Err(Diagnostic::new(
                format!("Unknown escape sequence '\\{}'", other),
                start,
            )),
            None => Err(Diagnostic::new("Unterminated escape sequence", start)),
        }
    }

    fn read_string(&mut self, start: Span) -> Result<String, Diagnostic> {
        let mut s = String::new();
        loop {
            match self.advance() {
                Some('"') => return Ok(s),
                Some('\\') => s.push(self.read_escape(start)?),
                Some('\n') => {
                    return Err(Diagnostic::new(
                        "Unterminated string literal (newline inside quotes)",
                        start,
                    ));
                }
                Some(c) => s.push(c),
                None => return Err(Diagnostic::new("Unterminated string literal", start)),
            }
        }
    }

    fn read_interp_string(&mut self, start: Span) -> Result<TokenKind, Diagnostic> {
        let mut segments = Vec::new();
        let mut buf = String::new();
        loop {
            match self.peek() {
                Some('"') => {
                    self.advance();
                    if !buf.is_empty() {
                        segments.push(InterpSegment::Text(buf));
                    }
                    return Ok(TokenKind::InterpString(segments));
                }
                Some('\\') => {
                    self.advance();
                    buf.push(self.read_escape(start)?);
                }
                Some('{') => {
                    if self.peek_at(1) == Some('{') {
                        self.advance();
                        self.advance();
                        buf.push('{');
                        continue;
                    }
                    if !buf.is_empty() {
                        segments.push(InterpSegment::Text(std::mem::take(&mut buf)));
                    }
                    self.advance(); // consume '{'
                    let expr_span = self.span();
                    let mut expr_src = String::new();
                    let mut depth = 1usize;
                    let mut in_str = false;
                    let mut in_char = false;
                    let mut prev_esc = false;
                    while let Some(c) = self.advance() {
                        if in_str {
                            expr_src.push(c);
                            if prev_esc {
                                prev_esc = false;
                            } else if c == '\\' {
                                prev_esc = true;
                            } else if c == '"' {
                                in_str = false;
                            }
                            continue;
                        }
                        if in_char {
                            expr_src.push(c);
                            if prev_esc {
                                prev_esc = false;
                            } else if c == '\\' {
                                prev_esc = true;
                            } else if c == '\'' {
                                in_char = false;
                            }
                            continue;
                        }
                        match c {
                            '"' => {
                                in_str = true;
                                expr_src.push(c);
                            }
                            '\'' => {
                                in_char = true;
                                expr_src.push(c);
                            }
                            '{' => {
                                depth += 1;
                                expr_src.push(c);
                            }
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                                expr_src.push(c);
                            }
                            _ => expr_src.push(c),
                        }
                    }
                    if depth != 0 {
                        return Err(Diagnostic::new(
                            "Unterminated '{...}' interpolation inside string",
                            expr_span,
                        ));
                    }
                    if expr_src.trim().is_empty() {
                        return Err(Diagnostic::new(
                            "Empty interpolation expression '{}' in string",
                            expr_span,
                        ));
                    }
                    segments.push(InterpSegment::Expr {
                        src: expr_src,
                        span: expr_span,
                    });
                }
                Some('}') if self.peek_at(1) == Some('}') => {
                    self.advance();
                    self.advance();
                    buf.push('}');
                }
                Some('\n') => {
                    return Err(Diagnostic::new(
                        "Unterminated interpolated string literal",
                        start,
                    ));
                }
                Some(c) => {
                    self.advance();
                    buf.push(c);
                }
                None => {
                    return Err(Diagnostic::new(
                        "Unterminated interpolated string literal",
                        start,
                    ));
                }
            }
        }
    }

    fn read_char(&mut self, start: Span) -> Result<char, Diagnostic> {
        let ch = match self.advance() {
            Some('\\') => self.read_escape(start)?,
            Some('\'') => return Err(Diagnostic::new("Empty character literal", start)),
            Some(c) => c,
            None => return Err(Diagnostic::new("Unterminated character literal", start)),
        };
        if self.advance() != Some('\'') {
            return Err(Diagnostic::new("Expected closing quote for char literal", start));
        }
        Ok(ch)
    }

    fn read_number(&mut self, start: Span) -> Result<TokenKind, Diagnostic> {
        let mut s = String::new();
        let mut is_float = false;

        if self.peek() == Some('0') && matches!(self.peek_at(1), Some('x' | 'X')) {
            self.advance();
            self.advance();
            while let Some(c) = self.peek() {
                if c.is_ascii_hexdigit() {
                    s.push(c);
                    self.advance();
                } else if c == '_' {
                    self.advance();
                } else {
                    break;
                }
            }
            let val = i64::from_str_radix(&s, 16)
                .map_err(|_| Diagnostic::new(format!("Invalid hex literal 0x{}", s), start))?;
            let is_long = self.match_ch('L') || self.match_ch('l');
            return Ok(TokenKind::IntLit(val, is_long));
        }

        if self.peek() == Some('0') && matches!(self.peek_at(1), Some('b' | 'B')) {
            self.advance();
            self.advance();
            while let Some(c) = self.peek() {
                if c == '0' || c == '1' {
                    s.push(c);
                    self.advance();
                } else if c == '_' {
                    self.advance();
                } else {
                    break;
                }
            }
            let val = i64::from_str_radix(&s, 2)
                .map_err(|_| Diagnostic::new(format!("Invalid binary literal 0b{}", s), start))?;
            let is_long = self.match_ch('L') || self.match_ch('l');
            return Ok(TokenKind::IntLit(val, is_long));
        }

        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                s.push(c);
                self.advance();
            } else if c == '_' {
                self.advance();
            } else {
                break;
            }
        }

        if self.peek() == Some('.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) {
            is_float = true;
            s.push('.');
            self.advance();
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    s.push(c);
                    self.advance();
                } else if c == '_' {
                    self.advance();
                } else {
                    break;
                }
            }
        }

        if matches!(self.peek(), Some('e' | 'E')) {
            is_float = true;
            s.push(self.advance().unwrap());
            if matches!(self.peek(), Some('+' | '-')) {
                s.push(self.advance().unwrap());
            }
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    s.push(c);
                    self.advance();
                } else {
                    break;
                }
            }
        }

        if is_float {
            if self.match_ch('f') || self.match_ch('F') {
                let val: f32 = s
                    .parse()
                    .map_err(|_| Diagnostic::new(format!("Invalid float literal '{}'", s), start))?;
                return Ok(TokenKind::FloatLit(val));
            }
            let _ = self.match_ch('d') || self.match_ch('D');
            let val: f64 = s
                .parse()
                .map_err(|_| Diagnostic::new(format!("Invalid double literal '{}'", s), start))?;
            return Ok(TokenKind::DoubleLit(val));
        }

        if self.match_ch('f') || self.match_ch('F') {
            let val: f32 = s
                .parse()
                .map_err(|_| Diagnostic::new(format!("Invalid float literal '{}'", s), start))?;
            return Ok(TokenKind::FloatLit(val));
        }
        if self.match_ch('d') || self.match_ch('D') {
            let val: f64 = s
                .parse()
                .map_err(|_| Diagnostic::new(format!("Invalid double literal '{}'", s), start))?;
            return Ok(TokenKind::DoubleLit(val));
        }

        let is_long_suffix = self.match_ch('L') || self.match_ch('l');
        let val: i64 = s
            .parse()
            .map_err(|_| Diagnostic::new(format!("Invalid integer literal '{}'", s), start))?;
        let is_long = is_long_suffix || val > i32::MAX as i64 || val < i32::MIN as i64;
        Ok(TokenKind::IntLit(val, is_long))
    }

    fn read_ident_or_keyword(&mut self) -> TokenKind {
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if is_ident_continue(c) {
                s.push(c);
                self.advance();
            } else {
                break;
            }
        }
        match s.as_str() {
            "var" => TokenKind::Var,
            "const" => TokenKind::Const,
            "bool" => TokenKind::Bool,
            "byte" => TokenKind::Byte,
            "char" => TokenKind::Char,
            "int" => TokenKind::Int,
            "long" => TokenKind::Long,
            "float" => TokenKind::Float,
            "double" => TokenKind::Double,
            "string" => TokenKind::StringKw,
            "void" => TokenKind::Void,
            "ptr" => TokenKind::Ptr,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "null" => TokenKind::Null,
            "if" => TokenKind::If,
            "else" => TokenKind::Else,
            "while" => TokenKind::While,
            "for" => TokenKind::For,
            "foreach" => TokenKind::Foreach,
            "in" => TokenKind::In,
            "switch" => TokenKind::Switch,
            "case" => TokenKind::Case,
            "default" => TokenKind::Default,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "return" => TokenKind::Return,
            "struct" => TokenKind::Struct,
            "class" => TokenKind::Class,
            "enum" => TokenKind::Enum,
            "new" => TokenKind::New,
            "this" => TokenKind::This,
            "using" => TokenKind::Using,
            "extern" => TokenKind::Extern,
            "export" => TokenKind::Export,
            "public" => TokenKind::Public,
            "private" => TokenKind::Private,
            "static" => TokenKind::Static,
            "unsafe" => TokenKind::Unsafe,
            "sizeof" => TokenKind::Sizeof,
            "as" => TokenKind::As,
            _ => TokenKind::Ident(s),
        }
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
