use crate::ast::*;
use crate::lexer::Lexer;
use crate::token::{Diagnostic, InterpSegment, Span, Token, TokenKind};

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    pub fn parse_program(&mut self) -> Result<Program, Diagnostic> {
        let mut usings = Vec::new();
        let mut items = Vec::new();

        while !self.is_eof() {
            if self.peek_kind() == &TokenKind::Using {
                usings.push(self.parse_using()?);
            } else {
                items.push(self.parse_item()?);
            }
        }

        Ok(Program { usings, items })
    }

    pub fn parse_single_expr(source: &str, origin: Span) -> Result<Expr, Diagnostic> {
        let tokens = Lexer::with_origin(source, origin).tokenize()?;
        let mut p = Parser::new(tokens);
        let expr = p.parse_expr()?;
        if !p.is_eof() {
            return Err(Diagnostic::new(
                "Unexpected trailing tokens in interpolated expression",
                p.peek().span,
            ));
        }
        Ok(expr)
    }

    fn parse_using(&mut self) -> Result<String, Diagnostic> {
        self.advance(); // 'using'
        let target = match self.peek_kind().clone() {
            TokenKind::StringLit(s) => {
                self.advance();
                s
            }
            TokenKind::Ident(first) => {
                let mut name = first;
                self.advance();
                while self.match_kind(&TokenKind::Dot) {
                    let seg = self.expect_ident()?;
                    name.push('.');
                    name.push_str(&seg);
                }
                name
            }
            _ => {
                return Err(Diagnostic::new(
                    "Expected namespace or file path after 'using'",
                    self.peek().span,
                ));
            }
        };
        self.eat_semi()?;
        Ok(target)
    }

    fn parse_item(&mut self) -> Result<Item, Diagnostic> {
        let saved = self.pos;
        let mut is_export = false;
        let mut is_static = false;
        let mut saw_modifier = false;

        loop {
            match self.peek_kind() {
                TokenKind::Public => {
                    self.advance();
                    saw_modifier = true;
                }
                TokenKind::Private => {
                    self.advance();
                    saw_modifier = true;
                }
                TokenKind::Static => {
                    self.advance();
                    is_static = true;
                    saw_modifier = true;
                }
                TokenKind::Export => {
                    self.advance();
                    is_export = true;
                    saw_modifier = true;
                }
                _ => break,
            }
        }

        match self.peek_kind() {
            TokenKind::Struct | TokenKind::Class => {
                return Ok(Item::Struct(self.parse_struct()?));
            }
            TokenKind::Enum => {
                return Ok(Item::Enum(self.parse_enum()?));
            }
            TokenKind::Extern => {
                return Ok(Item::Extern(self.parse_extern()?));
            }
            _ => {}
        }

        if self.looks_like_func_decl() {
            return Ok(Item::Func(self.parse_func(is_export, is_static, None)?));
        }

        if saw_modifier {
            if self.peek_kind() == &TokenKind::Const || self.looks_like_var_decl() {
                return Ok(Item::Global(self.parse_var_decl()?));
            }
            return Err(Diagnostic::new(
                "Expected function, struct, class, enum, or variable after modifier",
                self.peek().span,
            ));
        }

        self.pos = saved;
        if self.peek_kind() == &TokenKind::Const || self.looks_like_var_decl() {
            return Ok(Item::Global(self.parse_var_decl()?));
        }

        Ok(Item::Stmt(self.parse_stmt()?))
    }

    fn parse_struct(&mut self) -> Result<StructDecl, Diagnostic> {
        let span = self.peek().span;
        let is_class = self.advance().kind == TokenKind::Class;
        let name = self.expect_ident()?;
        self.expect(&TokenKind::LBrace, "Expected '{' to start struct/class body")?;

        let mut fields = Vec::new();
        let mut methods = Vec::new();

        while self.peek_kind() != &TokenKind::RBrace {
            if self.is_eof() {
                return Err(Diagnostic::new("Unterminated struct/class body", span));
            }
            let mut is_export = false;
            let mut is_static = false;
            loop {
                match self.peek_kind() {
                    TokenKind::Public | TokenKind::Private => {
                        self.advance();
                    }
                    TokenKind::Static => {
                        self.advance();
                        is_static = true;
                    }
                    TokenKind::Export => {
                        self.advance();
                        is_export = true;
                    }
                    _ => break,
                }
            }
            if self.looks_like_func_decl() {
                methods.push(self.parse_func(is_export, is_static, Some(name.clone()))?);
            } else {
                let fspan = self.peek().span;
                let ty = self.parse_type_expr()?;
                let fname = self.expect_ident()?;
                // Allow optional ignored initializer syntax `= expr` only with friendly error for now
                if self.peek_kind() == &TokenKind::Eq {
                    return Err(Diagnostic::new(
                        "Struct field default initializers are not supported yet; initialize fields with `new Type { Field = val }`",
                        self.peek().span,
                    ));
                }
                self.eat_semi()?;
                fields.push(FieldDecl {
                    name: fname,
                    ty,
                    span: fspan,
                });
            }
        }
        self.expect(&TokenKind::RBrace, "Expected '}' to close struct/class body")?;
        let _ = self.match_kind(&TokenKind::Semi);

        Ok(StructDecl {
            name,
            is_class,
            fields,
            methods,
            span,
        })
    }

    fn parse_enum(&mut self) -> Result<EnumDecl, Diagnostic> {
        let span = self.advance().span; // 'enum'
        let name = self.expect_ident()?;
        self.expect(&TokenKind::LBrace, "Expected '{' to start enum body")?;

        let mut variants = Vec::new();
        while self.peek_kind() != &TokenKind::RBrace {
            if self.is_eof() {
                return Err(Diagnostic::new("Unterminated enum body", span));
            }
            let vname = self.expect_ident()?;
            let val = if self.match_kind(&TokenKind::Eq) {
                let neg = self.match_kind(&TokenKind::Minus);
                match self.peek_kind().clone() {
                    TokenKind::IntLit(v, _) => {
                        self.advance();
                        Some(if neg { -v } else { v })
                    }
                    _ => {
                        return Err(Diagnostic::new(
                            "Expected integer literal for enum value",
                            self.peek().span,
                        ));
                    }
                }
            } else {
                None
            };
            variants.push((vname, val));
            if !self.match_kind(&TokenKind::Comma) {
                if self.peek_kind() != &TokenKind::RBrace {
                    // Allow newline-separated enum variants too
                    if !self.peek().newline_before {
                        return Err(Diagnostic::new(
                            "Expected ',' or '}' in enum declaration",
                            self.peek().span,
                        ));
                    }
                }
            }
        }
        self.expect(&TokenKind::RBrace, "Expected '}' to close enum body")?;
        let _ = self.match_kind(&TokenKind::Semi);

        Ok(EnumDecl {
            name,
            variants,
            span,
        })
    }

    fn parse_extern(&mut self) -> Result<ExternDecl, Diagnostic> {
        let span = self.advance().span; // 'extern'
        // Optional "C" ABI specifier
        if let TokenKind::StringLit(_) = self.peek_kind() {
            self.advance();
        }
        let ret_ty = self.parse_type_expr()?;
        let name = self.expect_ident()?;
        let params = self.parse_params()?;
        self.eat_semi()?;
        Ok(ExternDecl {
            name,
            params,
            ret_ty,
            span,
        })
    }

    fn parse_func(
        &mut self,
        is_export: bool,
        is_static: bool,
        owner_struct: Option<String>,
    ) -> Result<FuncDecl, Diagnostic> {
        let span = self.peek().span;
        let ret_ty = self.parse_type_expr()?;
        let name = self.expect_ident()?;
        let params = self.parse_params()?;

        let body = if self.match_kind(&TokenKind::FatArrow) {
            let expr = self.parse_expr()?;
            let espec = expr.span;
            self.eat_semi()?;
            if matches!(&ret_ty, TypeExpr::Named(n) if n == "void") {
                vec![Stmt {
                    kind: StmtKind::Expr(expr),
                    span: espec,
                }]
            } else {
                vec![Stmt {
                    kind: StmtKind::Return(Some(expr)),
                    span: espec,
                }]
            }
        } else {
            self.parse_block()?
        };

        Ok(FuncDecl {
            name,
            params,
            ret_ty,
            body,
            is_export,
            is_static,
            owner_struct,
            span,
        })
    }

    fn parse_params(&mut self) -> Result<Vec<Param>, Diagnostic> {
        self.expect(&TokenKind::LParen, "Expected '(' for parameter list")?;
        let mut params = Vec::new();
        while self.peek_kind() != &TokenKind::RParen {
            if self.is_eof() {
                return Err(Diagnostic::new(
                    "Unterminated parameter list",
                    self.peek().span,
                ));
            }
            let pspan = self.peek().span;
            let ty = self.parse_type_expr()?;
            let name = self.expect_ident()?;
            params.push(Param {
                name,
                ty,
                span: pspan,
            });
            if !self.match_kind(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "Expected ')' after parameter list")?;
        Ok(params)
    }

    fn parse_var_decl(&mut self) -> Result<VarDecl, Diagnostic> {
        let span = self.peek().span;
        let is_const = self.match_kind(&TokenKind::Const);
        let ty = self.parse_type_expr()?;
        let name = self.expect_ident()?;
        let init = if self.match_kind(&TokenKind::Eq) {
            Some(self.parse_expr()?)
        } else {
            None
        };
        if is_const && init.is_none() {
            return Err(Diagnostic::new(
                "Constant declaration requires an initial value",
                span,
            ));
        }
        self.eat_semi()?;
        Ok(VarDecl {
            name,
            ty,
            init,
            is_const,
            span,
        })
    }

    fn parse_type_expr(&mut self) -> Result<TypeExpr, Diagnostic> {
        let mut ty = match self.peek_kind().clone() {
            TokenKind::Var => {
                self.advance();
                TypeExpr::Var
            }
            TokenKind::Void => {
                self.advance();
                TypeExpr::Named("void".to_string())
            }
            TokenKind::Bool => {
                self.advance();
                TypeExpr::Named("bool".to_string())
            }
            TokenKind::Byte => {
                self.advance();
                TypeExpr::Named("byte".to_string())
            }
            TokenKind::Char => {
                self.advance();
                TypeExpr::Named("char".to_string())
            }
            TokenKind::Int => {
                self.advance();
                TypeExpr::Named("int".to_string())
            }
            TokenKind::Long => {
                self.advance();
                TypeExpr::Named("long".to_string())
            }
            TokenKind::Float => {
                self.advance();
                TypeExpr::Named("float".to_string())
            }
            TokenKind::Double => {
                self.advance();
                TypeExpr::Named("double".to_string())
            }
            TokenKind::StringKw => {
                self.advance();
                TypeExpr::Named("string".to_string())
            }
            TokenKind::Ptr => {
                self.advance();
                self.expect(&TokenKind::Lt, "Expected '<' after 'ptr', e.g. ptr<int>")?;
                let inner = self.parse_type_expr()?;
                self.expect(&TokenKind::Gt, "Expected '>' to close ptr<T>")?;
                TypeExpr::Ptr(Box::new(inner))
            }
            TokenKind::Ident(name) => {
                self.advance();
                TypeExpr::Named(name)
            }
            _ => {
                return Err(Diagnostic::new("Expected type name", self.peek().span));
            }
        };

        while self.peek_kind() == &TokenKind::LBracket
            && self.peek_at(1).map(|t| &t.kind) == Some(&TokenKind::RBracket)
        {
            self.advance();
            self.advance();
            ty = TypeExpr::Array(Box::new(ty));
        }

        Ok(ty)
    }

    fn try_consume_type_expr(&mut self) -> bool {
        match self.peek_kind() {
            TokenKind::Var
            | TokenKind::Void
            | TokenKind::Bool
            | TokenKind::Byte
            | TokenKind::Char
            | TokenKind::Int
            | TokenKind::Long
            | TokenKind::Float
            | TokenKind::Double
            | TokenKind::StringKw
            | TokenKind::Ident(_) => {
                self.pos += 1;
            }
            TokenKind::Ptr => {
                self.pos += 1;
                if self.peek_kind() != &TokenKind::Lt {
                    return false;
                }
                self.pos += 1;
                if !self.try_consume_type_expr() {
                    return false;
                }
                if self.peek_kind() != &TokenKind::Gt {
                    return false;
                }
                self.pos += 1;
            }
            _ => return false,
        }
        while self.peek_kind() == &TokenKind::LBracket
            && self.peek_at(1).map(|t| &t.kind) == Some(&TokenKind::RBracket)
        {
            self.pos += 2;
        }
        true
    }

    fn is_primitive_type_start(&self) -> bool {
        matches!(
            self.peek_kind(),
            TokenKind::Void
                | TokenKind::Bool
                | TokenKind::Byte
                | TokenKind::Char
                | TokenKind::Int
                | TokenKind::Long
                | TokenKind::Float
                | TokenKind::Double
                | TokenKind::StringKw
                | TokenKind::Ptr
        )
    }

    fn looks_like_func_decl(&mut self) -> bool {
        let saved = self.pos;
        let ok = self.try_consume_type_expr()
            && matches!(self.peek_kind(), TokenKind::Ident(_))
            && self.peek_at(1).map(|t| &t.kind) == Some(&TokenKind::LParen);
        let result = if ok {
            // Confirm matching ')' is followed by '{' or '=>'
            self.pos += 2; // ident, '('
            let mut depth = 1usize;
            while !self.is_eof() && depth > 0 {
                match self.advance().kind {
                    TokenKind::LParen => depth += 1,
                    TokenKind::RParen => depth -= 1,
                    _ => {}
                }
            }
            matches!(self.peek_kind(), TokenKind::LBrace | TokenKind::FatArrow)
        } else {
            false
        };
        self.pos = saved;
        result
    }

    fn looks_like_var_decl(&mut self) -> bool {
        let saved = self.pos;
        let result = self.try_consume_type_expr()
            && matches!(self.peek_kind(), TokenKind::Ident(_))
            && {
                let next = self.peek_at(1);
                matches!(
                    next.map(|t| &t.kind),
                    Some(TokenKind::Eq | TokenKind::Semi | TokenKind::RBrace | TokenKind::Eof)
                ) || next.is_some_and(|t| t.newline_before)
            };
        self.pos = saved;
        result
    }

    fn looks_like_cast(&mut self) -> bool {
        if self.peek_kind() != &TokenKind::LParen {
            return false;
        }
        let saved = self.pos;
        self.pos += 1;
        if !self.is_primitive_type_start() {
            self.pos = saved;
            return false;
        }
        let ok = self.try_consume_type_expr() && self.peek_kind() == &TokenKind::RParen;
        self.pos = saved;
        ok
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        let span = self.peek().span;
        self.expect(&TokenKind::LBrace, "Expected '{'")?;
        let mut stmts = Vec::new();
        while self.peek_kind() != &TokenKind::RBrace {
            if self.is_eof() {
                return Err(Diagnostic::new("Unterminated block '{'", span));
            }
            stmts.push(self.parse_stmt()?);
        }
        self.expect(&TokenKind::RBrace, "Expected '}'")?;
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let span = self.peek().span;
        match self.peek_kind().clone() {
            TokenKind::LBrace => Ok(Stmt {
                kind: StmtKind::Block(self.parse_block()?),
                span,
            }),
            TokenKind::Unsafe => {
                self.advance();
                Ok(Stmt {
                    kind: StmtKind::Unsafe(self.parse_block()?),
                    span,
                })
            }
            TokenKind::If => self.parse_if(),
            TokenKind::While => self.parse_while(),
            TokenKind::For => self.parse_for(),
            TokenKind::Foreach => self.parse_foreach(),
            TokenKind::Switch => self.parse_switch(),
            TokenKind::Return => {
                self.advance();
                let val = if matches!(
                    self.peek_kind(),
                    TokenKind::Semi | TokenKind::RBrace | TokenKind::Eof
                ) || self.peek().newline_before
                {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                self.eat_semi()?;
                Ok(Stmt {
                    kind: StmtKind::Return(val),
                    span,
                })
            }
            TokenKind::Break => {
                self.advance();
                self.eat_semi()?;
                Ok(Stmt {
                    kind: StmtKind::Break,
                    span,
                })
            }
            TokenKind::Continue => {
                self.advance();
                self.eat_semi()?;
                Ok(Stmt {
                    kind: StmtKind::Continue,
                    span,
                })
            }
            TokenKind::Semi => {
                self.advance();
                Ok(Stmt {
                    kind: StmtKind::Block(Vec::new()),
                    span,
                })
            }
            TokenKind::Const => Ok(Stmt {
                kind: StmtKind::VarDecl(self.parse_var_decl()?),
                span,
            }),
            _ => {
                if self.looks_like_var_decl() {
                    Ok(Stmt {
                        kind: StmtKind::VarDecl(self.parse_var_decl()?),
                        span,
                    })
                } else {
                    let expr = self.parse_expr()?;
                    self.eat_semi()?;
                    Ok(Stmt {
                        kind: StmtKind::Expr(expr),
                        span,
                    })
                }
            }
        }
    }

    fn parse_stmt_or_block(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        if self.peek_kind() == &TokenKind::LBrace {
            self.parse_block()
        } else {
            Ok(vec![self.parse_stmt()?])
        }
    }

    fn parse_if(&mut self) -> Result<Stmt, Diagnostic> {
        let span = self.advance().span; // 'if'
        let cond = if self.match_kind(&TokenKind::LParen) {
            let e = self.parse_expr()?;
            self.expect(&TokenKind::RParen, "Expected ')' after if condition")?;
            e
        } else {
            self.parse_expr()?
        };
        let then_body = self.parse_stmt_or_block()?;
        let else_body = if self.match_kind(&TokenKind::Else) {
            Some(self.parse_stmt_or_block()?)
        } else {
            None
        };
        Ok(Stmt {
            kind: StmtKind::If {
                cond,
                then_body,
                else_body,
            },
            span,
        })
    }

    fn parse_while(&mut self) -> Result<Stmt, Diagnostic> {
        let span = self.advance().span; // 'while'
        let cond = if self.match_kind(&TokenKind::LParen) {
            let e = self.parse_expr()?;
            self.expect(&TokenKind::RParen, "Expected ')' after while condition")?;
            e
        } else {
            self.parse_expr()?
        };
        let body = self.parse_stmt_or_block()?;
        Ok(Stmt {
            kind: StmtKind::While { cond, body },
            span,
        })
    }

    fn parse_for(&mut self) -> Result<Stmt, Diagnostic> {
        let span = self.advance().span; // 'for'
        self.expect(&TokenKind::LParen, "Expected '(' after 'for'")?;
        let init = if self.match_kind(&TokenKind::Semi) {
            None
        } else if self.looks_like_var_decl() {
            let vspan = self.peek().span;
            let ty = self.parse_type_expr()?;
            let name = self.expect_ident()?;
            let init_expr = if self.match_kind(&TokenKind::Eq) {
                Some(self.parse_expr()?)
            } else {
                None
            };
            self.expect(&TokenKind::Semi, "Expected ';' after for initializer")?;
            Some(Box::new(Stmt {
                kind: StmtKind::VarDecl(VarDecl {
                    name,
                    ty,
                    init: init_expr,
                    is_const: false,
                    span: vspan,
                }),
                span: vspan,
            }))
        } else {
            let e = self.parse_expr()?;
            let espan = e.span;
            self.expect(&TokenKind::Semi, "Expected ';' after for initializer")?;
            Some(Box::new(Stmt {
                kind: StmtKind::Expr(e),
                span: espan,
            }))
        };

        let cond = if self.match_kind(&TokenKind::Semi) {
            None
        } else {
            let e = self.parse_expr()?;
            self.expect(&TokenKind::Semi, "Expected ';' after for condition")?;
            Some(e)
        };

        let step = if self.peek_kind() == &TokenKind::RParen {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect(&TokenKind::RParen, "Expected ')' after for clauses")?;
        let body = self.parse_stmt_or_block()?;
        Ok(Stmt {
            kind: StmtKind::For {
                init,
                cond,
                step,
                body,
            },
            span,
        })
    }

    fn parse_foreach(&mut self) -> Result<Stmt, Diagnostic> {
        let span = self.advance().span; // 'foreach'
        self.expect(&TokenKind::LParen, "Expected '(' after 'foreach'")?;
        let item_ty = self.parse_type_expr()?;
        let item_name = self.expect_ident()?;
        self.expect(&TokenKind::In, "Expected 'in' in foreach loop")?;
        let iterable = self.parse_expr()?;
        self.expect(&TokenKind::RParen, "Expected ')' after foreach header")?;
        let body = self.parse_stmt_or_block()?;
        Ok(Stmt {
            kind: StmtKind::Foreach {
                item_name,
                item_ty,
                iterable,
                body,
            },
            span,
        })
    }

    fn parse_switch(&mut self) -> Result<Stmt, Diagnostic> {
        let span = self.advance().span; // 'switch'
        let expr = if self.match_kind(&TokenKind::LParen) {
            let e = self.parse_expr()?;
            self.expect(&TokenKind::RParen, "Expected ')' after switch expression")?;
            e
        } else {
            self.parse_expr()?
        };
        self.expect(&TokenKind::LBrace, "Expected '{' for switch body")?;
        let mut cases = Vec::new();
        let mut default = None;

        while self.peek_kind() != &TokenKind::RBrace {
            if self.is_eof() {
                return Err(Diagnostic::new("Unterminated switch block", span));
            }
            if self.match_kind(&TokenKind::Case) {
                let val = self.parse_expr()?;
                self.expect(&TokenKind::Colon, "Expected ':' after case value")?;
                let mut body = Vec::new();
                while !matches!(
                    self.peek_kind(),
                    TokenKind::Case | TokenKind::Default | TokenKind::RBrace | TokenKind::Eof
                ) {
                    body.push(self.parse_stmt()?);
                }
                cases.push(SwitchCase { value: val, body });
            } else if self.match_kind(&TokenKind::Default) {
                self.expect(&TokenKind::Colon, "Expected ':' after default")?;
                let mut body = Vec::new();
                while !matches!(
                    self.peek_kind(),
                    TokenKind::Case | TokenKind::Default | TokenKind::RBrace | TokenKind::Eof
                ) {
                    body.push(self.parse_stmt()?);
                }
                default = Some(body);
            } else {
                return Err(Diagnostic::new(
                    "Expected 'case' or 'default' inside switch block",
                    self.peek().span,
                ));
            }
        }
        self.expect(&TokenKind::RBrace, "Expected '}' to close switch block")?;
        Ok(Stmt {
            kind: StmtKind::Switch {
                expr,
                cases,
                default,
            },
            span,
        })
    }

    // Expressions (precedence climbing)
    pub fn parse_expr(&mut self) -> Result<Expr, Diagnostic> {
        self.parse_assign()
    }

    fn parse_assign(&mut self) -> Result<Expr, Diagnostic> {
        let left = self.parse_ternary()?;
        let op = match self.peek_kind() {
            TokenKind::Eq => Some(AssignOp::Assign),
            TokenKind::PlusEq => Some(AssignOp::AddAssign),
            TokenKind::MinusEq => Some(AssignOp::SubAssign),
            TokenKind::StarEq => Some(AssignOp::MulAssign),
            TokenKind::SlashEq => Some(AssignOp::DivAssign),
            TokenKind::PercentEq => Some(AssignOp::ModAssign),
            _ => None,
        };
        if let Some(op) = op {
            let span = self.advance().span;
            let value = self.parse_assign()?;
            return Ok(Expr::new(
                ExprKind::Assign {
                    target: Box::new(left),
                    op,
                    value: Box::new(value),
                },
                span,
            ));
        }
        Ok(left)
    }

    fn parse_ternary(&mut self) -> Result<Expr, Diagnostic> {
        let cond = self.parse_or()?;
        if self.match_kind(&TokenKind::Question) {
            let span = cond.span;
            let then_expr = self.parse_expr()?;
            self.expect(&TokenKind::Colon, "Expected ':' in ternary expression")?;
            let else_expr = self.parse_ternary()?;
            return Ok(Expr::new(
                ExprKind::Ternary {
                    cond: Box::new(cond),
                    then_expr: Box::new(then_expr),
                    else_expr: Box::new(else_expr),
                },
                span,
            ));
        }
        Ok(cond)
    }

    fn parse_or(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_and()?;
        while self.match_kind(&TokenKind::PipePipe) {
            let span = left.span;
            let right = self.parse_and()?;
            left = Expr::new(
                ExprKind::Binary {
                    op: BinOp::Or,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_bit_or()?;
        while self.match_kind(&TokenKind::AmpAmp) {
            let span = left.span;
            let right = self.parse_bit_or()?;
            left = Expr::new(
                ExprKind::Binary {
                    op: BinOp::And,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(left)
    }

    fn parse_bit_or(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_bit_xor()?;
        while self.match_kind(&TokenKind::Pipe) {
            let span = left.span;
            let right = self.parse_bit_xor()?;
            left = Expr::new(
                ExprKind::Binary {
                    op: BinOp::BitOr,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(left)
    }

    fn parse_bit_xor(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_bit_and()?;
        while self.match_kind(&TokenKind::Caret) {
            let span = left.span;
            let right = self.parse_bit_and()?;
            left = Expr::new(
                ExprKind::Binary {
                    op: BinOp::BitXor,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(left)
    }

    fn parse_bit_and(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_equality()?;
        while self.match_kind(&TokenKind::Amp) {
            let span = left.span;
            let right = self.parse_equality()?;
            left = Expr::new(
                ExprKind::Binary {
                    op: BinOp::BitAnd,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_cmp()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::EqEq => Some(BinOp::Eq),
                TokenKind::BangEq => Some(BinOp::Ne),
                _ => None,
            };
            let Some(op) = op else { break };
            let span = self.advance().span;
            let right = self.parse_cmp()?;
            left = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(left)
    }

    fn parse_cmp(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_shift()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Lt => Some(BinOp::Lt),
                TokenKind::LtEq => Some(BinOp::Le),
                TokenKind::Gt => Some(BinOp::Gt),
                TokenKind::GtEq => Some(BinOp::Ge),
                _ => None,
            };
            let Some(op) = op else { break };
            let span = self.advance().span;
            let right = self.parse_shift()?;
            left = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(left)
    }

    fn parse_shift(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_add()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::LtLt => Some(BinOp::Shl),
                TokenKind::GtGt => Some(BinOp::Shr),
                _ => None,
            };
            let Some(op) = op else { break };
            let span = self.advance().span;
            let right = self.parse_add()?;
            left = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_mul()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Plus => Some(BinOp::Add),
                TokenKind::Minus => Some(BinOp::Sub),
                _ => None,
            };
            let Some(op) = op else { break };
            let span = self.advance().span;
            let right = self.parse_mul()?;
            left = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Star => Some(BinOp::Mul),
                TokenKind::Slash => Some(BinOp::Div),
                TokenKind::Percent => Some(BinOp::Mod),
                _ => None,
            };
            let Some(op) = op else { break };
            let span = self.advance().span;
            let right = self.parse_unary()?;
            left = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, Diagnostic> {
        if self.looks_like_cast() {
            let span = self.advance().span; // '('
            let ty = self.parse_type_expr()?;
            self.expect(&TokenKind::RParen, "Expected ')' in cast")?;
            let expr = self.parse_unary()?;
            return Ok(Expr::new(
                ExprKind::Cast {
                    ty,
                    expr: Box::new(expr),
                },
                span,
            ));
        }

        let span = self.peek().span;
        match self.peek_kind() {
            TokenKind::Minus => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    span,
                ))
            }
            TokenKind::Bang => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(expr),
                    },
                    span,
                ))
            }
            TokenKind::Tilde => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::BitNot,
                        expr: Box::new(expr),
                    },
                    span,
                ))
            }
            TokenKind::Amp => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::AddrOf,
                        expr: Box::new(expr),
                    },
                    span,
                ))
            }
            TokenKind::Star => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Deref,
                        expr: Box::new(expr),
                    },
                    span,
                ))
            }
            TokenKind::PlusPlus => {
                self.advance();
                let target = self.parse_unary()?;
                Ok(Expr::new(
                    ExprKind::PreIncDec {
                        is_inc: true,
                        target: Box::new(target),
                    },
                    span,
                ))
            }
            TokenKind::MinusMinus => {
                self.advance();
                let target = self.parse_unary()?;
                Ok(Expr::new(
                    ExprKind::PreIncDec {
                        is_inc: false,
                        target: Box::new(target),
                    },
                    span,
                ))
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek_kind() {
                TokenKind::LParen => {
                    let span = self.advance().span;
                    let mut args = Vec::new();
                    while self.peek_kind() != &TokenKind::RParen {
                        if self.is_eof() {
                            return Err(Diagnostic::new("Unterminated call argument list", span));
                        }
                        args.push(self.parse_expr()?);
                        if !self.match_kind(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen, "Expected ')' after arguments")?;
                    expr = Expr::new(
                        ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                        },
                        span,
                    );
                }
                TokenKind::Dot => {
                    let span = self.advance().span;
                    let name = self.expect_ident()?;
                    expr = Expr::new(
                        ExprKind::Field {
                            target: Box::new(expr),
                            name,
                        },
                        span,
                    );
                }
                TokenKind::LBracket => {
                    let span = self.advance().span;
                    let index = self.parse_expr()?;
                    self.expect(&TokenKind::RBracket, "Expected ']' after index")?;
                    expr = Expr::new(
                        ExprKind::Index {
                            target: Box::new(expr),
                            index: Box::new(index),
                        },
                        span,
                    );
                }
                TokenKind::PlusPlus if !self.peek().newline_before => {
                    let span = self.advance().span;
                    expr = Expr::new(
                        ExprKind::PostIncDec {
                            is_inc: true,
                            target: Box::new(expr),
                        },
                        span,
                    );
                }
                TokenKind::MinusMinus if !self.peek().newline_before => {
                    let span = self.advance().span;
                    expr = Expr::new(
                        ExprKind::PostIncDec {
                            is_inc: false,
                            target: Box::new(expr),
                        },
                        span,
                    );
                }
                TokenKind::As => {
                    let span = self.advance().span;
                    let ty = self.parse_type_expr()?;
                    expr = Expr::new(
                        ExprKind::Cast {
                            ty,
                            expr: Box::new(expr),
                        },
                        span,
                    );
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, Diagnostic> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::IntLit(v, is_long) => {
                self.advance();
                Ok(Expr::new(ExprKind::IntLit(v, is_long), tok.span))
            }
            TokenKind::DoubleLit(v) => {
                self.advance();
                Ok(Expr::new(ExprKind::DoubleLit(v), tok.span))
            }
            TokenKind::FloatLit(v) => {
                self.advance();
                Ok(Expr::new(ExprKind::FloatLit(v), tok.span))
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr::new(ExprKind::BoolLit(true), tok.span))
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr::new(ExprKind::BoolLit(false), tok.span))
            }
            TokenKind::Null => {
                self.advance();
                Ok(Expr::new(ExprKind::NullLit, tok.span))
            }
            TokenKind::CharLit(c) => {
                self.advance();
                Ok(Expr::new(ExprKind::CharLit(c), tok.span))
            }
            TokenKind::StringLit(s) => {
                self.advance();
                Ok(Expr::new(ExprKind::StringLit(s), tok.span))
            }
            TokenKind::InterpString(segs) => {
                self.advance();
                let mut items = Vec::new();
                for seg in segs {
                    match seg {
                        InterpSegment::Text(t) => items.push(InterpItem::Text(t)),
                        InterpSegment::Expr { src, span } => {
                            let expr = Parser::parse_single_expr(&src, span)?;
                            items.push(InterpItem::Expr(expr));
                        }
                    }
                }
                Ok(Expr::new(ExprKind::InterpString(items), tok.span))
            }
            TokenKind::Ident(name) => {
                self.advance();
                Ok(Expr::new(ExprKind::Ident(name), tok.span))
            }
            TokenKind::This => {
                self.advance();
                Ok(Expr::new(ExprKind::This, tok.span))
            }
            TokenKind::Sizeof => {
                self.advance();
                self.expect(&TokenKind::LParen, "Expected '(' after sizeof")?;
                let ty = self.parse_type_expr()?;
                self.expect(&TokenKind::RParen, "Expected ')' after sizeof type")?;
                Ok(Expr::new(ExprKind::SizeOf(ty), tok.span))
            }
            TokenKind::LParen => {
                self.advance();
                let expr = self.parse_expr()?;
                self.expect(&TokenKind::RParen, "Expected ')'")?;
                Ok(expr)
            }
            TokenKind::LBracket => {
                self.advance();
                let mut elems = Vec::new();
                while self.peek_kind() != &TokenKind::RBracket {
                    if self.is_eof() {
                        return Err(Diagnostic::new("Unterminated array literal", tok.span));
                    }
                    elems.push(self.parse_expr()?);
                    if !self.match_kind(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBracket, "Expected ']' to close array literal")?;
                Ok(Expr::new(ExprKind::ArrayLit(elems), tok.span))
            }
            TokenKind::New => self.parse_new(tok.span),
            _ => Err(Diagnostic::new(
                format!("Expected expression, found {:?}", tok.kind),
                tok.span,
            )),
        }
    }

    fn parse_new(&mut self, span: Span) -> Result<Expr, Diagnostic> {
        self.advance(); // 'new'
        // Check primitive/struct array: new int[10] or new int[] { 1, 2, 3 }
        if self.is_primitive_type_start() {
            let elem_ty = self.parse_type_expr()?;
            if let TypeExpr::Array(_) = elem_ty {
                // new int[] { 1, 2, 3 }
                self.expect(&TokenKind::LBrace, "Expected '{' for array initializer")?;
                let mut elems = Vec::new();
                while self.peek_kind() != &TokenKind::RBrace {
                    elems.push(self.parse_expr()?);
                    if !self.match_kind(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace, "Expected '}' after array initializer")?;
                return Ok(Expr::new(ExprKind::ArrayLit(elems), span));
            }
            self.expect(&TokenKind::LBracket, "Expected '[' for array allocation")?;
            let len = self.parse_expr()?;
            self.expect(&TokenKind::RBracket, "Expected ']' after array size")?;
            return Ok(Expr::new(
                ExprKind::NewArray {
                    elem_ty,
                    len: Box::new(len),
                },
                span,
            ));
        }

        let name = self.expect_ident()?;
        if self.match_kind(&TokenKind::LBracket) {
            if self.match_kind(&TokenKind::RBracket) {
                self.expect(&TokenKind::LBrace, "Expected '{' for array initializer")?;
                let mut elems = Vec::new();
                while self.peek_kind() != &TokenKind::RBrace {
                    elems.push(self.parse_expr()?);
                    if !self.match_kind(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace, "Expected '}' after array initializer")?;
                return Ok(Expr::new(ExprKind::ArrayLit(elems), span));
            }
            let len = self.parse_expr()?;
            self.expect(&TokenKind::RBracket, "Expected ']' after array size")?;
            return Ok(Expr::new(
                ExprKind::NewArray {
                    elem_ty: TypeExpr::Named(name),
                    len: Box::new(len),
                },
                span,
            ));
        }

        let mut args = Vec::new();
        if self.match_kind(&TokenKind::LParen) {
            while self.peek_kind() != &TokenKind::RParen {
                args.push(self.parse_expr()?);
                if !self.match_kind(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "Expected ')' after constructor args")?;
        }

        let mut fields = Vec::new();
        if self.match_kind(&TokenKind::LBrace) {
            while self.peek_kind() != &TokenKind::RBrace {
                if self.is_eof() {
                    return Err(Diagnostic::new(
                        "Unterminated object initializer",
                        self.peek().span,
                    ));
                }
                let fname = self.expect_ident()?;
                self.expect(&TokenKind::Eq, "Expected '=' in object initializer")?;
                let fval = self.parse_expr()?;
                fields.push((fname, fval));
                if !self.match_kind(&TokenKind::Comma) {
                    if self.peek_kind() != &TokenKind::RBrace && !self.peek().newline_before {
                        return Err(Diagnostic::new(
                            "Expected ',' or '}' in object initializer",
                            self.peek().span,
                        ));
                    }
                }
            }
            self.expect(&TokenKind::RBrace, "Expected '}' to close initializer")?;
        }

        Ok(Expr::new(
            ExprKind::NewStruct { name, fields, args },
            span,
        ))
    }

    // Token helpers
    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn peek_at(&self, delta: usize) -> Option<&Token> {
        self.tokens.get(self.pos + delta)
    }

    fn peek_kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    fn is_eof(&self) -> bool {
        self.peek().is_eof()
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if !tok.is_eof() {
            self.pos += 1;
        }
        tok
    }

    fn match_kind(&mut self, kind: &TokenKind) -> bool {
        if self.peek_kind() == kind {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, msg: &str) -> Result<Token, Diagnostic> {
        if self.peek_kind() == kind {
            Ok(self.advance())
        } else {
            Err(Diagnostic::new(msg, self.peek().span))
        }
    }

    fn expect_ident(&mut self) -> Result<String, Diagnostic> {
        match self.peek_kind().clone() {
            TokenKind::Ident(s) => {
                self.advance();
                Ok(s)
            }
            _ => Err(Diagnostic::new(
                format!("Expected identifier, found {:?}", self.peek_kind()),
                self.peek().span,
            )),
        }
    }

    fn eat_semi(&mut self) -> Result<(), Diagnostic> {
        if self.match_kind(&TokenKind::Semi) {
            return Ok(());
        }
        if self.is_eof()
            || self.peek_kind() == &TokenKind::RBrace
            || self.peek().newline_before
        {
            return Ok(());
        }
        Err(Diagnostic::new(
            "Expected ';' or newline after statement",
            self.peek().span,
        ))
    }
}
