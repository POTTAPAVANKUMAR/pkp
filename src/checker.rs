use std::collections::HashMap;

use crate::ast::*;
use crate::token::{Diagnostic, Span};

#[derive(Debug, Clone)]
pub struct FieldInfo {
    pub name: String,
    pub ty: Type,
    pub offset: usize,
}

#[derive(Debug, Clone)]
pub struct StructInfo {
    #[allow(dead_code)]
    pub name: String,
    #[allow(dead_code)]
    pub is_class: bool,
    pub fields: Vec<FieldInfo>,
    pub field_map: HashMap<String, usize>,
    pub methods: HashMap<String, FuncSig>,
    pub byte_size: usize,
    pub align: usize,
}

#[derive(Debug, Clone)]
pub struct FuncSig {
    pub name: String,
    pub c_name: String,
    pub params: Vec<(String, Type)>,
    pub ret_ty: Type,
    pub is_extern: bool,
    pub is_export: bool,
    pub is_static: bool,
    #[allow(dead_code)]
    pub owner_struct: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CheckedProgram {
    pub program: Program,
    pub structs: HashMap<String, StructInfo>,
    pub struct_order: Vec<String>,
    pub enums: HashMap<String, HashMap<String, i64>>,
    pub enum_order: Vec<String>,
    pub funcs: HashMap<String, FuncSig>,
    pub globals: HashMap<String, Type>,
    pub ui_callbacks: Vec<String>,
    pub ui_callback_ids: HashMap<String, u32>,
    pub uses_ui: bool,
    pub main_func: Option<String>, // "Main" or "Program__Main"
}

pub struct Checker {
    structs: HashMap<String, StructInfo>,
    struct_order: Vec<String>,
    enums: HashMap<String, HashMap<String, i64>>,
    enum_order: Vec<String>,
    funcs: HashMap<String, FuncSig>,
    globals: HashMap<String, Type>,
    scopes: Vec<HashMap<String, Type>>,
    ui_callbacks: Vec<String>,
    ui_callback_ids: HashMap<String, u32>,
    uses_ui: bool,
    current_ret_ty: Option<Type>,
    current_struct: Option<String>,
    loop_depth: usize,
    main_func: Option<String>,
}

impl Checker {
    pub fn new() -> Self {
        Self {
            structs: HashMap::new(),
            struct_order: Vec::new(),
            enums: HashMap::new(),
            enum_order: Vec::new(),
            funcs: HashMap::new(),
            globals: HashMap::new(),
            scopes: Vec::new(),
            ui_callbacks: Vec::new(),
            ui_callback_ids: HashMap::new(),
            uses_ui: false,
            current_ret_ty: None,
            current_struct: None,
            loop_depth: 0,
            main_func: None,
        }
    }

    pub fn check(mut self, mut program: Program) -> Result<CheckedProgram, Diagnostic> {
        // Pass 1: register enums and struct/class names
        for item in &program.items {
            match item {
                Item::Enum(e) => {
                    let mut map = HashMap::new();
                    let mut next = 0i64;
                    for (vname, explicit) in &e.variants {
                        if let Some(v) = explicit {
                            next = *v;
                        }
                        map.insert(vname.clone(), next);
                        next += 1;
                    }
                    self.enums.insert(e.name.clone(), map);
                    self.enum_order.push(e.name.clone());
                }
                Item::Struct(s) => {
                    if self.structs.contains_key(&s.name) {
                        return Err(Diagnostic::new(
                            format!("Duplicate struct/class '{}'", s.name),
                            s.span,
                        ));
                    }
                    self.structs.insert(
                        s.name.clone(),
                        StructInfo {
                            name: s.name.clone(),
                            is_class: s.is_class,
                            fields: Vec::new(),
                            field_map: HashMap::new(),
                            methods: HashMap::new(),
                            byte_size: 8,
                            align: 4,
                        },
                    );
                    self.struct_order.push(s.name.clone());
                }
                _ => {}
            }
        }

        // Pass 2: resolve struct fields & compute layouts (handles value types and pointers)
        let struct_decls: Vec<StructDecl> = program
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Struct(s) => Some(s.clone()),
                _ => None,
            })
            .collect();

        for s in &struct_decls {
            let mut fields = Vec::new();
            let mut field_map = HashMap::new();
            let mut offset = 0usize;
            let mut max_align = 1usize;

            for f in &s.fields {
                let fty = self.resolve_type(&f.ty, f.span)?;
                let (sz, al) = self.type_size_align(&fty);
                max_align = max_align.max(al);
                if al > 1 && offset % al != 0 {
                    offset += al - (offset % al);
                }
                field_map.insert(f.name.clone(), fields.len());
                fields.push(FieldInfo {
                    name: f.name.clone(),
                    ty: fty,
                    offset,
                });
                offset += sz;
            }
            if max_align > 1 && offset % max_align != 0 {
                offset += max_align - (offset % max_align);
            }
            let info = self.structs.get_mut(&s.name).unwrap();
            info.fields = fields;
            info.field_map = field_map;
            info.byte_size = offset.max(4);
            info.align = max_align.max(4);
        }

        // Pass 3: register externs, functions, methods
        for item in &program.items {
            match item {
                Item::Extern(ext) => {
                    let mut params = Vec::new();
                    for p in &ext.params {
                        params.push((p.name.clone(), self.resolve_type(&p.ty, p.span)?));
                    }
                    let ret_ty = self.resolve_type(&ext.ret_ty, ext.span)?;
                    self.funcs.insert(
                        ext.name.clone(),
                        FuncSig {
                            name: ext.name.clone(),
                            c_name: ext.name.clone(),
                            params,
                            ret_ty,
                            is_extern: true,
                            is_export: false,
                            is_static: true,
                            owner_struct: None,
                        },
                    );
                }
                Item::Func(f) => {
                    let mut params = Vec::new();
                    for p in &f.params {
                        params.push((p.name.clone(), self.resolve_type(&p.ty, p.span)?));
                    }
                    let ret_ty = self.resolve_type(&f.ret_ty, f.span)?;
                    let c_name = if f.name == "Main" {
                        self.main_func = Some("pkp_user_Main".to_string());
                        "pkp_user_Main".to_string()
                    } else {
                        format!("pkp_fn_{}", f.name)
                    };
                    self.funcs.insert(
                        f.name.clone(),
                        FuncSig {
                            name: f.name.clone(),
                            c_name,
                            params,
                            ret_ty,
                            is_extern: false,
                            is_export: f.is_export,
                            is_static: f.is_static,
                            owner_struct: None,
                        },
                    );
                }
                Item::Struct(s) => {
                    for m in &s.methods {
                        let mut params = Vec::new();
                        for p in &m.params {
                            params.push((p.name.clone(), self.resolve_type(&p.ty, p.span)?));
                        }
                        let ret_ty = self.resolve_type(&m.ret_ty, m.span)?;
                        let c_name = format!("pkp_m_{}_{}", s.name, m.name);
                        let sig = FuncSig {
                            name: m.name.clone(),
                            c_name: c_name.clone(),
                            params,
                            ret_ty,
                            is_extern: false,
                            is_export: m.is_export,
                            is_static: m.is_static,
                            owner_struct: Some(s.name.clone()),
                        };
                        if m.name == "Main" && m.is_static && self.main_func.is_none() {
                            self.main_func = Some(c_name.clone());
                        }
                        self.structs
                            .get_mut(&s.name)
                            .unwrap()
                            .methods
                            .insert(m.name.clone(), sig);
                    }
                }
                _ => {}
            }
        }

        // Pass 4: register globals first so functions can reference them
        let mut items = std::mem::take(&mut program.items);
        for item in &mut items {
            if let Item::Global(g) = item {
                let gty = self.check_var_decl_type(g, true)?;
                self.globals.insert(g.name.clone(), gty);
            }
        }

        // Pass 5: typecheck top-level statements, functions, and methods
        self.scopes.push(HashMap::new());
        for item in &mut items {
            match item {
                Item::Global(_) => {
                    // Already checked above
                }
                Item::Stmt(stmt) => {
                    self.check_stmt(stmt)?;
                }
                Item::Func(f) => {
                    self.check_func(f, None)?;
                }
                Item::Struct(s) => {
                    let sname = s.name.clone();
                    for m in &mut s.methods {
                        self.check_func(m, Some(&sname))?;
                    }
                }
                Item::Enum(_) | Item::Extern(_) => {}
            }
        }
        self.scopes.pop();

        program.items = items;

        Ok(CheckedProgram {
            program,
            structs: self.structs,
            struct_order: self.struct_order,
            enums: self.enums,
            enum_order: self.enum_order,
            funcs: self.funcs,
            globals: self.globals,
            ui_callbacks: self.ui_callbacks,
            ui_callback_ids: self.ui_callback_ids,
            uses_ui: self.uses_ui,
            main_func: self.main_func,
        })
    }

    pub fn type_size_align(&self, ty: &Type) -> (usize, usize) {
        match ty {
            Type::Void => (0, 1),
            Type::Bool | Type::Byte | Type::Char => (1, 1),
            Type::Int | Type::Float | Type::Enum(_) => (4, 4),
            Type::Long | Type::Double => (8, 8),
            Type::String | Type::Ptr(_) | Type::Array(_) | Type::FuncRef(_) | Type::Null => (4, 4),
            Type::Struct(name) => self
                .structs
                .get(name)
                .map(|s| (s.byte_size, s.align))
                .unwrap_or((8, 4)),
            Type::Unknown => (4, 4),
        }
    }

    fn resolve_type(&self, te: &TypeExpr, span: Span) -> Result<Type, Diagnostic> {
        match te {
            TypeExpr::Var => Ok(Type::Unknown),
            TypeExpr::Array(inner) => Ok(Type::Array(Box::new(self.resolve_type(inner, span)?))),
            TypeExpr::Ptr(inner) => Ok(Type::Ptr(Box::new(self.resolve_type(inner, span)?))),
            TypeExpr::Named(n) => match n.as_str() {
                "void" => Ok(Type::Void),
                "bool" => Ok(Type::Bool),
                "byte" => Ok(Type::Byte),
                "char" => Ok(Type::Char),
                "int" => Ok(Type::Int),
                "long" => Ok(Type::Long),
                "float" => Ok(Type::Float),
                "double" => Ok(Type::Double),
                "string" => Ok(Type::String),
                other => {
                    if self.structs.contains_key(other) {
                        Ok(Type::Struct(other.to_string()))
                    } else if self.enums.contains_key(other) {
                        Ok(Type::Enum(other.to_string()))
                    } else {
                        Err(Diagnostic::new(
                            format!("Unknown type '{}'", other),
                            span,
                        ))
                    }
                }
            },
        }
    }

    fn check_func(&mut self, f: &mut FuncDecl, owner: Option<&str>) -> Result<(), Diagnostic> {
        let ret_ty = self.resolve_type(&f.ret_ty, f.span)?;
        let prev_ret = self.current_ret_ty.replace(ret_ty);
        let prev_struct = self.current_struct.clone();
        self.current_struct = if f.is_static {
            None
        } else {
            owner.map(|s| s.to_string())
        };

        self.scopes.push(HashMap::new());
        for p in &f.params {
            let pty = self.resolve_type(&p.ty, p.span)?;
            self.scopes.last_mut().unwrap().insert(p.name.clone(), pty);
        }
        for s in &mut f.body {
            self.check_stmt(s)?;
        }
        self.scopes.pop();
        self.current_ret_ty = prev_ret;
        self.current_struct = prev_struct;
        Ok(())
    }

    fn check_var_decl_type(
        &mut self,
        decl: &mut VarDecl,
        is_global: bool,
    ) -> Result<Type, Diagnostic> {
        let annotated = self.resolve_type(&decl.ty, decl.span)?;
        let init_ty = if let Some(init) = &mut decl.init {
            Some(self.check_expr(init)?)
        } else {
            None
        };

        let final_ty = match (&annotated, &init_ty) {
            (Type::Unknown, Some(t)) => {
                if *t == Type::Void {
                    return Err(Diagnostic::new(
                        format!("Cannot infer type of '{}' from void expression", decl.name),
                        decl.span,
                    ));
                }
                if *t == Type::Null {
                    return Err(Diagnostic::new(
                        format!("Cannot infer type of '{}' from null; specify an explicit type", decl.name),
                        decl.span,
                    ));
                }
                t.clone()
            }
            (Type::Unknown, None) => {
                return Err(Diagnostic::new(
                    format!("Variable '{}' using 'var' requires an initializer", decl.name),
                    decl.span,
                ));
            }
            (a, Some(i)) => {
                if !self.is_assignable(a, i) {
                    return Err(Diagnostic::new(
                        format!(
                            "Cannot assign {} to '{}' of type {}",
                            i.display_name(),
                            decl.name,
                            a.display_name()
                        ),
                        decl.span,
                    ));
                }
                a.clone()
            }
            (a, None) => a.clone(),
        };

        if !is_global {
            self.scopes
                .last_mut()
                .unwrap()
                .insert(decl.name.clone(), final_ty.clone());
        }
        Ok(final_ty)
    }

    fn is_assignable(&self, target: &Type, value: &Type) -> bool {
        if target == value {
            return true;
        }
        if matches!(target, Type::Ptr(_)) && *value == Type::Null {
            return true;
        }
        if matches!(target, Type::Ptr(inner) if matches!(inner.as_ref(), Type::Void))
            && matches!(value, Type::Ptr(_))
        {
            return true;
        }
        if matches!(value, Type::Ptr(inner) if matches!(inner.as_ref(), Type::Void))
            && matches!(target, Type::Ptr(_))
        {
            return true;
        }
        if *target == Type::String && *value == Type::Null {
            return true;
        }
        if target.is_numeric() && value.is_numeric() {
            // Allow clean widening / literal friendliness (e.g., int -> double, int -> byte/char/long/float)
            if matches!(target, Type::Double | Type::Float | Type::Long | Type::Int | Type::Byte | Type::Char)
                && value.is_integer()
            {
                return true;
            }
            if *target == Type::Double && *value == Type::Float {
                return true;
            }
        }
        false
    }

    fn check_stmt(&mut self, stmt: &mut Stmt) -> Result<(), Diagnostic> {
        match &mut stmt.kind {
            StmtKind::VarDecl(decl) => {
                let _ = self.check_var_decl_type(decl, false)?;
            }
            StmtKind::Expr(expr) => {
                self.check_expr(expr)?;
            }
            StmtKind::Block(body) | StmtKind::Unsafe(body) => {
                self.scopes.push(HashMap::new());
                for s in body {
                    self.check_stmt(s)?;
                }
                self.scopes.pop();
            }
            StmtKind::If {
                cond,
                then_body,
                else_body,
            } => {
                let cty = self.check_expr(cond)?;
                if cty != Type::Bool && !cty.is_integer() {
                    return Err(Diagnostic::new(
                        format!("if condition must be bool, found {}", cty.display_name()),
                        cond.span,
                    ));
                }
                self.scopes.push(HashMap::new());
                for s in then_body {
                    self.check_stmt(s)?;
                }
                self.scopes.pop();
                if let Some(eb) = else_body {
                    self.scopes.push(HashMap::new());
                    for s in eb {
                        self.check_stmt(s)?;
                    }
                    self.scopes.pop();
                }
            }
            StmtKind::While { cond, body } => {
                let cty = self.check_expr(cond)?;
                if cty != Type::Bool && !cty.is_integer() {
                    return Err(Diagnostic::new(
                        format!("while condition must be bool, found {}", cty.display_name()),
                        cond.span,
                    ));
                }
                self.loop_depth += 1;
                self.scopes.push(HashMap::new());
                for s in body {
                    self.check_stmt(s)?;
                }
                self.scopes.pop();
                self.loop_depth -= 1;
            }
            StmtKind::For {
                init,
                cond,
                step,
                body,
            } => {
                self.scopes.push(HashMap::new());
                if let Some(i) = init {
                    self.check_stmt(i)?;
                }
                if let Some(c) = cond {
                    let cty = self.check_expr(c)?;
                    if cty != Type::Bool && !cty.is_integer() {
                        return Err(Diagnostic::new(
                            format!("for condition must be bool, found {}", cty.display_name()),
                            c.span,
                        ));
                    }
                }
                if let Some(st) = step {
                    self.check_expr(st)?;
                }
                self.loop_depth += 1;
                for s in body {
                    self.check_stmt(s)?;
                }
                self.loop_depth -= 1;
                self.scopes.pop();
            }
            StmtKind::Foreach {
                item_name,
                item_ty,
                iterable,
                body,
            } => {
                let iter_ty = self.check_expr(iterable)?;
                let elem_ty = match iter_ty {
                    Type::Array(inner) => *inner,
                    Type::String => Type::Char,
                    other => {
                        return Err(Diagnostic::new(
                            format!("Cannot iterate over type {}", other.display_name()),
                            iterable.span,
                        ));
                    }
                };
                let annotated = self.resolve_type(item_ty, stmt.span)?;
                let final_ty = if annotated == Type::Unknown {
                    elem_ty
                } else {
                    annotated
                };
                self.scopes.push(HashMap::new());
                self.scopes
                    .last_mut()
                    .unwrap()
                    .insert(item_name.clone(), final_ty.clone());
                // Write back concrete type name for codegen convenience
                *item_ty = type_to_expr(&final_ty);
                self.loop_depth += 1;
                for s in body {
                    self.check_stmt(s)?;
                }
                self.loop_depth -= 1;
                self.scopes.pop();
            }
            StmtKind::Switch {
                expr,
                cases,
                default,
            } => {
                let _ety = self.check_expr(expr)?;
                self.loop_depth += 1; // allow break inside switch
                for c in cases {
                    self.check_expr(&mut c.value)?;
                    self.scopes.push(HashMap::new());
                    for s in &mut c.body {
                        self.check_stmt(s)?;
                    }
                    self.scopes.pop();
                }
                if let Some(def) = default {
                    self.scopes.push(HashMap::new());
                    for s in def {
                        self.check_stmt(s)?;
                    }
                    self.scopes.pop();
                }
                self.loop_depth -= 1;
            }
            StmtKind::Return(val) => {
                let expected = self.current_ret_ty.clone().unwrap_or(Type::Void);
                match val {
                    Some(e) => {
                        let actual = self.check_expr(e)?;
                        if expected == Type::Void {
                            return Err(Diagnostic::new(
                                "Cannot return a value from a void function",
                                stmt.span,
                            ));
                        }
                        if !self.is_assignable(&expected, &actual) {
                            return Err(Diagnostic::new(
                                format!(
                                    "Return type mismatch: expected {}, found {}",
                                    expected.display_name(),
                                    actual.display_name()
                                ),
                                e.span,
                            ));
                        }
                    }
                    None => {
                        if expected != Type::Void {
                            return Err(Diagnostic::new(
                                format!(
                                    "Function must return a value of type {}",
                                    expected.display_name()
                                ),
                                stmt.span,
                            ));
                        }
                    }
                }
            }
            StmtKind::Break => {
                if self.loop_depth == 0 {
                    return Err(Diagnostic::new(
                        "'break' used outside of a loop or switch",
                        stmt.span,
                    ));
                }
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    return Err(Diagnostic::new(
                        "'continue' used outside of a loop",
                        stmt.span,
                    ));
                }
            }
        }
        Ok(())
    }

    fn lookup_var(&self, name: &str) -> Option<Type> {
        for scope in self.scopes.iter().rev() {
            if let Some(ty) = scope.get(name) {
                return Some(ty.clone());
            }
        }
        self.globals.get(name).cloned()
    }

    fn register_callback(&mut self, fn_name: &str) -> u32 {
        if let Some(&id) = self.ui_callback_ids.get(fn_name) {
            id
        } else {
            let id = self.ui_callbacks.len() as u32 + 1;
            self.ui_callbacks.push(fn_name.to_string());
            self.ui_callback_ids.insert(fn_name.to_string(), id);
            id
        }
    }

    fn check_expr(&mut self, expr: &mut Expr) -> Result<Type, Diagnostic> {
        let span = expr.span;
        let ty = match &mut expr.kind {
            ExprKind::IntLit(_, is_long) => {
                if *is_long {
                    Type::Long
                } else {
                    Type::Int
                }
            }
            ExprKind::DoubleLit(_) => Type::Double,
            ExprKind::FloatLit(_) => Type::Float,
            ExprKind::BoolLit(_) => Type::Bool,
            ExprKind::CharLit(_) => Type::Char,
            ExprKind::StringLit(_) => Type::String,
            ExprKind::NullLit => Type::Null,
            ExprKind::InterpString(items) => {
                for item in items {
                    if let InterpItem::Expr(e) = item {
                        self.check_expr(e)?;
                    }
                }
                Type::String
            }
            ExprKind::This => {
                if let Some(sname) = &self.current_struct {
                    Type::Struct(sname.clone())
                } else {
                    return Err(Diagnostic::new("'this' used outside of a struct/class method", span));
                }
            }
            ExprKind::Ident(name) => {
                if let Some(ty) = self.lookup_var(name) {
                    ty
                } else if let Some(sname) = self.current_struct.clone() {
                    if let Some(sinfo) = self.structs.get(&sname) {
                        if let Some(&fidx) = sinfo.field_map.get(name) {
                            let fty = sinfo.fields[fidx].ty.clone();
                            let fname = name.clone();
                            expr.kind = ExprKind::Field {
                                target: Box::new(Expr {
                                    kind: ExprKind::This,
                                    span,
                                    resolved_ty: Type::Struct(sname),
                                }),
                                name: fname,
                            };
                            fty
                        } else if self.funcs.contains_key(name) {
                            Type::FuncRef(name.clone())
                        } else {
                            return Err(Diagnostic::new(
                                format!("Unknown identifier '{}'", name),
                                span,
                            ));
                        }
                    } else {
                        return Err(Diagnostic::new(
                            format!("Unknown identifier '{}'", name),
                            span,
                        ));
                    }
                } else if self.funcs.contains_key(name) {
                    let cb = name.clone();
                    let _ = self.register_callback(&cb);
                    Type::FuncRef(cb)
                } else {
                    return Err(Diagnostic::new(
                        format!("Unknown identifier '{}'", name),
                        span,
                    ));
                }
            }
            ExprKind::Binary { op, left, right } => {
                let lt = self.check_expr(left)?;
                let rt = self.check_expr(right)?;
                match op {
                    BinOp::Add if lt == Type::String || rt == Type::String => Type::String,
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                        if lt.is_numeric() && rt.is_numeric() {
                            numeric_promote(&lt, &rt)
                        } else if matches!(op, BinOp::Add | BinOp::Sub)
                            && matches!(lt, Type::Ptr(_))
                            && rt.is_integer()
                        {
                            lt
                        } else {
                            return Err(Diagnostic::new(
                                format!(
                                    "Cannot apply {:?} to {} and {}",
                                    op,
                                    lt.display_name(),
                                    rt.display_name()
                                ),
                                span,
                            ));
                        }
                    }
                    BinOp::Eq | BinOp::Ne => Type::Bool,
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        if (lt.is_numeric() && rt.is_numeric())
                            || (lt == Type::String && rt == Type::String)
                            || (matches!(lt, Type::Enum(_)) && lt == rt)
                        {
                            Type::Bool
                        } else {
                            return Err(Diagnostic::new(
                                format!(
                                    "Cannot compare {} and {}",
                                    lt.display_name(),
                                    rt.display_name()
                                ),
                                span,
                            ));
                        }
                    }
                    BinOp::And | BinOp::Or => Type::Bool,
                    BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                        if lt.is_integer() && rt.is_integer() {
                            if lt == Type::Long || rt == Type::Long {
                                Type::Long
                            } else {
                                Type::Int
                            }
                        } else {
                            return Err(Diagnostic::new(
                                "Bitwise operators require integer operands",
                                span,
                            ));
                        }
                    }
                }
            }
            ExprKind::Unary { op, expr: inner } => {
                let it = self.check_expr(inner)?;
                match op {
                    UnaryOp::Neg => {
                        if !it.is_numeric() {
                            return Err(Diagnostic::new("Unary '-' requires a numeric type", span));
                        }
                        it
                    }
                    UnaryOp::Not => Type::Bool,
                    UnaryOp::BitNot => {
                        if !it.is_integer() {
                            return Err(Diagnostic::new("Unary '~' requires an integer type", span));
                        }
                        it
                    }
                    UnaryOp::AddrOf => Type::Ptr(Box::new(it)),
                    UnaryOp::Deref => match it {
                        Type::Ptr(pointee) => *pointee,
                        other => {
                            return Err(Diagnostic::new(
                                format!("Cannot dereference non-pointer type {}", other.display_name()),
                                span,
                            ));
                        }
                    },
                }
            }
            ExprKind::PreIncDec { target, .. } | ExprKind::PostIncDec { target, .. } => {
                let tt = self.check_expr(target)?;
                if !tt.is_numeric() && !matches!(tt, Type::Ptr(_)) {
                    return Err(Diagnostic::new(
                        "++/-- requires a numeric or pointer target",
                        span,
                    ));
                }
                tt
            }
            ExprKind::Assign { target, op, value } => {
                let tt = self.check_expr(target)?;
                let vt = self.check_expr(value)?;
                if *op == AssignOp::Assign {
                    if !self.is_assignable(&tt, &vt) {
                        return Err(Diagnostic::new(
                            format!(
                                "Cannot assign {} to {}",
                                vt.display_name(),
                                tt.display_name()
                            ),
                            span,
                        ));
                    }
                } else if *op == AssignOp::AddAssign && tt == Type::String {
                    // string += any is allowed
                } else if !tt.is_numeric() || !vt.is_numeric() {
                    return Err(Diagnostic::new(
                        "Compound assignment requires numeric operands",
                        span,
                    ));
                }
                tt
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let _ = self.check_expr(cond)?;
                let tt = self.check_expr(then_expr)?;
                let et = self.check_expr(else_expr)?;
                if tt == et {
                    tt
                } else if tt.is_numeric() && et.is_numeric() {
                    numeric_promote(&tt, &et)
                } else {
                    tt
                }
            }
            ExprKind::Cast { ty, expr: inner } => {
                self.check_expr(inner)?;
                self.resolve_type(ty, span)?
            }
            ExprKind::SizeOf(ty) => {
                let _ = self.resolve_type(ty, span)?;
                Type::Int
            }
            ExprKind::ArrayLit(elems) => {
                if elems.is_empty() {
                    Type::Array(Box::new(Type::Int))
                } else {
                    let first = self.check_expr(&mut elems[0])?;
                    for e in &mut elems[1..] {
                        self.check_expr(e)?;
                    }
                    Type::Array(Box::new(first))
                }
            }
            ExprKind::NewArray { elem_ty, len } => {
                let _ = self.check_expr(len)?;
                let et = self.resolve_type(elem_ty, span)?;
                Type::Array(Box::new(et))
            }
            ExprKind::NewStruct { name, fields, args } => {
                let Some(sinfo) = self.structs.get(name).cloned() else {
                    return Err(Diagnostic::new(
                        format!("Unknown struct/class '{}'", name),
                        span,
                    ));
                };
                for (fname, fexpr) in fields {
                    let vt = self.check_expr(fexpr)?;
                    let Some(&idx) = sinfo.field_map.get(fname) else {
                        return Err(Diagnostic::new(
                            format!("Struct '{}' has no field '{}'", name, fname),
                            fexpr.span,
                        ));
                    };
                    let fty = &sinfo.fields[idx].ty;
                    if !self.is_assignable(fty, &vt) {
                        return Err(Diagnostic::new(
                            format!(
                                "Field '{}.{}' expects {}, got {}",
                                name,
                                fname,
                                fty.display_name(),
                                vt.display_name()
                            ),
                            fexpr.span,
                        ));
                    }
                }
                if !args.is_empty() && args.len() != sinfo.fields.len() {
                    return Err(Diagnostic::new(
                        format!(
                            "new {}() expects {} args (matching field order), got {}",
                            name,
                            sinfo.fields.len(),
                            args.len()
                        ),
                        span,
                    ));
                }
                for a in args {
                    self.check_expr(a)?;
                }
                Type::Struct(name.clone())
            }
            ExprKind::Index { target, index } => {
                let tt = self.check_expr(target)?;
                let it = self.check_expr(index)?;
                if !it.is_integer() {
                    return Err(Diagnostic::new("Array/pointer index must be an integer", index.span));
                }
                match tt {
                    Type::Array(inner) => *inner,
                    Type::Ptr(inner) => *inner,
                    Type::String => Type::Char,
                    other => {
                        return Err(Diagnostic::new(
                            format!("Cannot index into type {}", other.display_name()),
                            span,
                        ));
                    }
                }
            }
            ExprKind::Field { target, name } => {
                // Check static enum/namespace access first: Enum.Variant
                if let ExprKind::Ident(base) = &target.kind {
                    if self.lookup_var(base).is_none() {
                        if let Some(variants) = self.enums.get(base) {
                            if variants.contains_key(name) {
                                let t = Type::Enum(base.clone());
                                target.resolved_ty = t.clone();
                                expr.resolved_ty = t.clone();
                                return Ok(t);
                            } else {
                                return Err(Diagnostic::new(
                                    format!("Enum '{}' has no variant '{}'", base, name),
                                    span,
                                ));
                            }
                        }
                        if matches!(base.as_str(), "Console" | "Math" | "Memory" | "UI") {
                            if base == "UI" {
                                self.uses_ui = true;
                            }
                            expr.resolved_ty = Type::Unknown;
                            return Ok(Type::Unknown);
                        }
                        if let Some(sinfo) = self.structs.get(base) {
                            if let Some(sig) = sinfo.methods.get(name) {
                                let rt = sig.ret_ty.clone();
                                expr.resolved_ty = rt.clone();
                                return Ok(rt);
                            }
                        }
                    }
                }

                let tt = self.check_expr(target)?;
                match &tt {
                    Type::Array(_) if name == "Length" => Type::Int,
                    Type::String if name == "Length" => Type::Int,
                    Type::Struct(sname) => {
                        let sinfo = self.structs.get(sname).unwrap();
                        if let Some(&idx) = sinfo.field_map.get(name) {
                            sinfo.fields[idx].ty.clone()
                        } else if let Some(sig) = sinfo.methods.get(name) {
                            sig.ret_ty.clone()
                        } else {
                            return Err(Diagnostic::new(
                                format!("Type '{}' has no field or method '{}'", sname, name),
                                span,
                            ));
                        }
                    }
                    Type::Ptr(inner) => match inner.as_ref() {
                        Type::Struct(sname) => {
                            let sinfo = self.structs.get(sname).unwrap();
                            if let Some(&idx) = sinfo.field_map.get(name) {
                                sinfo.fields[idx].ty.clone()
                            } else if let Some(sig) = sinfo.methods.get(name) {
                                sig.ret_ty.clone()
                            } else {
                                return Err(Diagnostic::new(
                                    format!("Type '{}' has no field '{}'", sname, name),
                                    span,
                                ));
                            }
                        }
                        _ => {
                            return Err(Diagnostic::new(
                                format!("Cannot access field '{}' on {}", name, tt.display_name()),
                                span,
                            ));
                        }
                    },
                    other => {
                        return Err(Diagnostic::new(
                            format!("Cannot access field '{}' on {}", name, other.display_name()),
                            span,
                        ));
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                // Handle built-in namespace calls: Console.*, Math.*, Memory.*, UI.*
                if let ExprKind::Field { target, name } = &mut callee.kind {
                    if let ExprKind::Ident(ns) = &target.kind {
                        if self.lookup_var(ns).is_none() {
                            match ns.as_str() {
                                "Console" => {
                                    for a in args.iter_mut() {
                                        self.check_expr(a)?;
                                    }
                                    expr.resolved_ty = Type::Void;
                                    return Ok(Type::Void);
                                }
                                "Math" => {
                                    for a in args.iter_mut() {
                                        self.check_expr(a)?;
                                    }
                                    let rt = if name == "Abs"
                                        && args.first().is_some_and(|a| a.resolved_ty == Type::Int)
                                    {
                                        Type::Int
                                    } else {
                                        Type::Double
                                    };
                                    expr.resolved_ty = rt.clone();
                                    return Ok(rt);
                                }
                                "Memory" => {
                                    for a in args.iter_mut() {
                                        self.check_expr(a)?;
                                    }
                                    let rt = match name.as_str() {
                                        "Alloc" => Type::Ptr(Box::new(Type::Byte)),
                                        "ReadByte" => Type::Byte,
                                        "Free" | "WriteByte" => Type::Void,
                                        other => {
                                            return Err(Diagnostic::new(
                                                format!("Unknown Memory function '{}'", other),
                                                span,
                                            ));
                                        }
                                    };
                                    expr.resolved_ty = rt.clone();
                                    return Ok(rt);
                                }
                                "UI" => {
                                    self.uses_ui = true;
                                    for a in args.iter_mut() {
                                        self.check_expr(a)?;
                                    }
                                    expr.resolved_ty = Type::Void;
                                    return Ok(Type::Void);
                                }
                                sname if self.structs.contains_key(sname) => {
                                    let sinfo = self.structs.get(sname).unwrap().clone();
                                    if let Some(sig) = sinfo.methods.get(name) {
                                        for a in args.iter_mut() {
                                            self.check_expr(a)?;
                                        }
                                        let rt = sig.ret_ty.clone();
                                        expr.resolved_ty = rt.clone();
                                        return Ok(rt);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }

                    // Instance method call: obj.Method(...) or arr.Add(...)
                    let obj_ty = self.check_expr(target)?;
                    for a in args.iter_mut() {
                        self.check_expr(a)?;
                    }
                    match obj_ty {
                        Type::Array(_) if name == "Add" => {
                            expr.resolved_ty = Type::Void;
                            return Ok(Type::Void);
                        }
                        Type::Struct(sname) => {
                            let sinfo = self.structs.get(&sname).unwrap();
                            let Some(sig) = sinfo.methods.get(name) else {
                                return Err(Diagnostic::new(
                                    format!("Struct '{}' has no method '{}'", sname, name),
                                    span,
                                ));
                            };
                            if args.len() != sig.params.len() {
                                return Err(Diagnostic::new(
                                    format!(
                                        "Method '{}.{}' expects {} arg(s), got {}",
                                        sname,
                                        name,
                                        sig.params.len(),
                                        args.len()
                                    ),
                                    span,
                                ));
                            }
                            let rt = sig.ret_ty.clone();
                            expr.resolved_ty = rt.clone();
                            return Ok(rt);
                        }
                        Type::Ptr(inner) if matches!(inner.as_ref(), Type::Struct(_)) => {
                            if let Type::Struct(sname) = inner.as_ref() {
                                let sinfo = self.structs.get(sname).unwrap();
                                let Some(sig) = sinfo.methods.get(name) else {
                                    return Err(Diagnostic::new(
                                        format!("Struct '{}' has no method '{}'", sname, name),
                                        span,
                                    ));
                                };
                                let rt = sig.ret_ty.clone();
                                expr.resolved_ty = rt.clone();
                                return Ok(rt);
                            }
                            unreachable!()
                        }
                        other => {
                            return Err(Diagnostic::new(
                                format!("Cannot call method '{}' on {}", name, other.display_name()),
                                span,
                            ));
                        }
                    }
                }

                // Regular function call or easy print() alias
                if let ExprKind::Ident(fname) = &callee.kind {
                    if fname == "print" || fname == "println" {
                        for a in args.iter_mut() {
                            self.check_expr(a)?;
                        }
                        expr.resolved_ty = Type::Void;
                        return Ok(Type::Void);
                    }
                    // Implicit `this.Method()` inside struct method
                    if let Some(sname) = self.current_struct.clone() {
                        if let Some(sinfo) = self.structs.get(&sname) {
                            if let Some(sig) = sinfo.methods.get(fname).cloned() {
                                for a in args.iter_mut() {
                                    self.check_expr(a)?;
                                }
                                let mname = fname.clone();
                                *callee = Box::new(Expr {
                                    kind: ExprKind::Field {
                                        target: Box::new(Expr {
                                            kind: ExprKind::This,
                                            span,
                                            resolved_ty: Type::Struct(sname),
                                        }),
                                        name: mname,
                                    },
                                    span,
                                    resolved_ty: sig.ret_ty.clone(),
                                });
                                expr.resolved_ty = sig.ret_ty.clone();
                                return Ok(sig.ret_ty);
                            }
                        }
                    }
                    if let Some(sig) = self.funcs.get(fname).cloned() {
                        if args.len() != sig.params.len() {
                            return Err(Diagnostic::new(
                                format!(
                                    "Function '{}' expects {} argument(s), got {}",
                                    fname,
                                    sig.params.len(),
                                    args.len()
                                ),
                                span,
                            ));
                        }
                        for (a, (_, pty)) in args.iter_mut().zip(sig.params.iter()) {
                            let at = self.check_expr(a)?;
                            if !self.is_assignable(pty, &at) {
                                return Err(Diagnostic::new(
                                    format!(
                                        "Argument to '{}' expects {}, got {}",
                                        fname,
                                        pty.display_name(),
                                        at.display_name()
                                    ),
                                    a.span,
                                ));
                            }
                        }
                        expr.resolved_ty = sig.ret_ty.clone();
                        return Ok(sig.ret_ty);
                    }
                    return Err(Diagnostic::new(
                        format!("Unknown function '{}'", fname),
                        span,
                    ));
                }

                return Err(Diagnostic::new("Expression is not callable", span));
            }
        };
        expr.resolved_ty = ty.clone();
        Ok(ty)
    }
}

fn numeric_promote(a: &Type, b: &Type) -> Type {
    if *a == Type::Double || *b == Type::Double {
        Type::Double
    } else if *a == Type::Float || *b == Type::Float {
        Type::Float
    } else if *a == Type::Long || *b == Type::Long {
        Type::Long
    } else {
        Type::Int
    }
}

fn type_to_expr(ty: &Type) -> TypeExpr {
    match ty {
        Type::Array(inner) => TypeExpr::Array(Box::new(type_to_expr(inner))),
        Type::Ptr(inner) => TypeExpr::Ptr(Box::new(type_to_expr(inner))),
        other => TypeExpr::Named(other.display_name()),
    }
}
