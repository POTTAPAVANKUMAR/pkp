use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::ast::*;
use crate::checker::{CheckedProgram, StructInfo};

pub struct COutput {
    pub header: String,
    pub source: String,
}

pub fn generate_c(checked: &CheckedProgram) -> COutput {
    let mut gen = CGen::new(checked);
    gen.emit_all()
}

struct CGen<'a> {
    checked: &'a CheckedProgram,
    header: String,
    src: String,
    indent: usize,
    array_types: Vec<Type>,
    array_type_set: HashSet<String>,
    local_scopes: Vec<HashSet<String>>,
    current_struct: Option<String>,
    tmp_counter: usize,
}

impl<'a> CGen<'a> {
    fn new(checked: &'a CheckedProgram) -> Self {
        Self {
            checked,
            header: String::new(),
            src: String::new(),
            indent: 0,
            array_types: Vec::new(),
            array_type_set: HashSet::new(),
            local_scopes: Vec::new(),
            current_struct: None,
            tmp_counter: 0,
        }
    }

    fn next_tmp(&mut self) -> String {
        self.tmp_counter += 1;
        format!("_pkp_t{}", self.tmp_counter)
    }

    fn emit_all(&mut self) -> COutput {
        self.collect_array_types();
        self.emit_header();
        self.emit_source();
        COutput {
            header: std::mem::take(&mut self.header),
            source: std::mem::take(&mut self.src),
        }
    }

    fn register_arr_type(&mut self, elem: &Type) {
        let key = self.arr_suffix(elem);
        if self.array_type_set.insert(key) {
            // Ensure nested array types are registered first
            if let Type::Array(inner) = elem {
                self.register_arr_type(inner);
            }
            self.array_types.push(elem.clone());
        }
    }

    fn arr_suffix(&self, elem: &Type) -> String {
        match elem {
            Type::Void => "void".to_string(),
            Type::Bool => "bool".to_string(),
            Type::Byte => "u8".to_string(),
            Type::Char => "char".to_string(),
            Type::Int => "i32".to_string(),
            Type::Long => "i64".to_string(),
            Type::Float => "f32".to_string(),
            Type::Double => "f64".to_string(),
            Type::String => "str".to_string(),
            Type::Enum(n) => format!("e_{}", n),
            Type::Struct(n) => format!("s_{}", n),
            Type::Ptr(inner) => format!("p_{}", self.arr_suffix(inner)),
            Type::Array(inner) => format!("a_{}", self.arr_suffix(inner)),
            _ => "i32".to_string(),
        }
    }

    fn arr_c_type(&mut self, elem: &Type) -> String {
        self.register_arr_type(elem);
        format!("pkp_arr_{}", self.arr_suffix(elem))
    }

    fn c_type(&mut self, ty: &Type) -> String {
        match ty {
            Type::Void => "void".to_string(),
            Type::Bool => "bool".to_string(),
            Type::Byte => "uint8_t".to_string(),
            Type::Char => "char".to_string(),
            Type::Int => "int32_t".to_string(),
            Type::Long => "int64_t".to_string(),
            Type::Float => "float".to_string(),
            Type::Double => "double".to_string(),
            Type::String => "const char*".to_string(),
            Type::Ptr(inner) => format!("{}*", self.c_type(inner)),
            Type::Array(inner) => self.arr_c_type(inner),
            Type::Struct(n) => format!("pkp_s_{}", n),
            Type::Enum(_) => "int32_t".to_string(),
            Type::FuncRef(_) => "int32_t".to_string(),
            Type::Null => "void*".to_string(),
            Type::Unknown => "int32_t".to_string(),
        }
    }

    fn resolve_te(&self, te: &TypeExpr) -> Type {
        match te {
            TypeExpr::Var => Type::Unknown,
            TypeExpr::Array(inner) => Type::Array(Box::new(self.resolve_te(inner))),
            TypeExpr::Ptr(inner) => Type::Ptr(Box::new(self.resolve_te(inner))),
            TypeExpr::Named(n) => match n.as_str() {
                "void" => Type::Void,
                "bool" => Type::Bool,
                "byte" => Type::Byte,
                "char" => Type::Char,
                "int" => Type::Int,
                "long" => Type::Long,
                "float" => Type::Float,
                "double" => Type::Double,
                "string" => Type::String,
                other => {
                    if self.checked.structs.contains_key(other) {
                        Type::Struct(other.to_string())
                    } else if self.checked.enums.contains_key(other) {
                        Type::Enum(other.to_string())
                    } else {
                        Type::Int
                    }
                }
            },
        }
    }

    fn collect_array_types(&mut self) {
        // Seed common array types
        for t in [Type::Int, Type::Double, Type::String, Type::Byte, Type::Bool] {
            self.register_arr_type(&t);
        }
        for ty in self.checked.globals.values() {
            self.scan_type(ty);
        }
        for s in self.checked.structs.values() {
            for f in &s.fields {
                self.scan_type(&f.ty);
            }
        }
        let items = self.checked.program.items.clone();
        for item in &items {
            match item {
                Item::Global(g) => {
                    if let Some(e) = &g.init {
                        self.scan_expr(e);
                    }
                }
                Item::Stmt(st) => self.scan_stmt(st),
                Item::Func(f) => {
                    for p in &f.params {
                        let t = self.resolve_te(&p.ty);
                        self.scan_type(&t);
                    }
                    let rt = self.resolve_te(&f.ret_ty);
                    self.scan_type(&rt);
                    for st in &f.body {
                        self.scan_stmt(st);
                    }
                }
                Item::Struct(s) => {
                    for m in &s.methods {
                        for st in &m.body {
                            self.scan_stmt(st);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn scan_type(&mut self, ty: &Type) {
        if let Type::Array(inner) = ty {
            self.register_arr_type(inner);
        }
    }

    fn scan_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::VarDecl(v) => {
                let t = self.resolve_te(&v.ty);
                self.scan_type(&t);
                if let Some(e) = &v.init {
                    self.scan_type(&e.resolved_ty);
                    self.scan_expr(e);
                }
            }
            StmtKind::Expr(e) => self.scan_expr(e),
            StmtKind::Block(b) | StmtKind::Unsafe(b) => {
                for s in b {
                    self.scan_stmt(s);
                }
            }
            StmtKind::If {
                cond,
                then_body,
                else_body,
            } => {
                self.scan_expr(cond);
                for s in then_body {
                    self.scan_stmt(s);
                }
                if let Some(eb) = else_body {
                    for s in eb {
                        self.scan_stmt(s);
                    }
                }
            }
            StmtKind::While { cond, body } => {
                self.scan_expr(cond);
                for s in body {
                    self.scan_stmt(s);
                }
            }
            StmtKind::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    self.scan_stmt(i);
                }
                if let Some(c) = cond {
                    self.scan_expr(c);
                }
                if let Some(st) = step {
                    self.scan_expr(st);
                }
                for s in body {
                    self.scan_stmt(s);
                }
            }
            StmtKind::Foreach { iterable, body, .. } => {
                self.scan_expr(iterable);
                for s in body {
                    self.scan_stmt(s);
                }
            }
            StmtKind::Switch {
                expr,
                cases,
                default,
            } => {
                self.scan_expr(expr);
                for c in cases {
                    self.scan_expr(&c.value);
                    for s in &c.body {
                        self.scan_stmt(s);
                    }
                }
                if let Some(def) = default {
                    for s in def {
                        self.scan_stmt(s);
                    }
                }
            }
            StmtKind::Return(Some(e)) => self.scan_expr(e),
            _ => {}
        }
    }

    fn scan_expr(&mut self, expr: &Expr) {
        self.scan_type(&expr.resolved_ty);
        match &expr.kind {
            ExprKind::ArrayLit(elems) => {
                for e in elems {
                    self.scan_expr(e);
                }
            }
            ExprKind::NewArray { elem_ty, len } => {
                let t = self.resolve_te(elem_ty);
                self.register_arr_type(&t);
                self.scan_expr(len);
            }
            ExprKind::NewStruct { fields, args, .. } => {
                for (_, f) in fields {
                    self.scan_expr(f);
                }
                for a in args {
                    self.scan_expr(a);
                }
            }
            ExprKind::Binary { left, right, .. } => {
                self.scan_expr(left);
                self.scan_expr(right);
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Cast { expr: e, .. }
            | ExprKind::PreIncDec { target: e, .. }
            | ExprKind::PostIncDec { target: e, .. } => self.scan_expr(e),
            ExprKind::Assign { target, value, .. } => {
                self.scan_expr(target);
                self.scan_expr(value);
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.scan_expr(cond);
                self.scan_expr(then_expr);
                self.scan_expr(else_expr);
            }
            ExprKind::Call { callee, args } => {
                self.scan_expr(callee);
                for a in args {
                    self.scan_expr(a);
                }
            }
            ExprKind::Field { target, .. } => self.scan_expr(target),
            ExprKind::Index { target, index } => {
                self.scan_expr(target);
                self.scan_expr(index);
            }
            ExprKind::InterpString(items) => {
                for it in items {
                    if let InterpItem::Expr(e) = it {
                        self.scan_expr(e);
                    }
                }
            }
            _ => {}
        }
    }

    fn emit_header(&mut self) {
        self.header.push_str(
            r#"/* Generated by the PKP compiler (pkp v0.1.0) */
#ifndef PKP_APP_H
#define PKP_APP_H

#include <stdint.h>
#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct pkp_ui_callbacks_t {
    void (*on_print)(const char* text, bool newline);
    void (*on_clear)(void);
    void (*on_theme)(const char* theme);
    void (*on_title)(const char* title);
    void (*on_heading)(const char* text);
    void (*on_text)(const char* text);
    void (*on_stat)(const char* label, const char* value);
    void (*on_progress)(double value, double max_val);
    void (*on_button)(const char* label, int32_t callback_id);
    void (*on_input)(const char* placeholder, int32_t callback_id);
    void (*on_begin_row)(void);
    void (*on_end_row)(void);
    void (*on_begin_col)(void);
    void (*on_end_col)(void);
    void (*on_begin_card)(void);
    void (*on_end_card)(void);
    void (*on_divider)(void);
} pkp_ui_callbacks_t;

void pkp_set_ui_callbacks(const pkp_ui_callbacks_t* callbacks);
void pkp_main(void);
void pkp_ui_dispatch(int32_t callback_id);
void pkp_ui_dispatch_str(int32_t callback_id, const char* value);

"#,
        );

        // Export user functions marked `export`
        for sig in self.checked.funcs.values() {
            if sig.is_export && !sig.is_extern {
                let ret = self.c_type(&sig.ret_ty);
                let mut params = Vec::new();
                for (pname, pty) in &sig.params {
                    params.push(format!("{} {}", self.c_type(pty), pname));
                }
                let plist = if params.is_empty() {
                    "void".to_string()
                } else {
                    params.join(", ")
                };
                writeln!(self.header, "{} {}({});", ret, sig.c_name, plist).unwrap();
            }
        }

        self.header.push_str(
            r#"
#ifdef __cplusplus
}
#endif

#endif /* PKP_APP_H */
"#,
        );
    }

    fn emit_source(&mut self) {
        self.src.push_str(
            r#"/* Generated by the PKP compiler (pkp v0.1.0) — Native C11 Target */
#include "pkp_app.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>

/* ---- Minimal PKP Runtime ---- */
static const pkp_ui_callbacks_t* _pkp_cb = NULL;
static int32_t _pkp_render_fn = 0;

void pkp_set_ui_callbacks(const pkp_ui_callbacks_t* callbacks) {
    _pkp_cb = callbacks;
}

static char* pkp_strdup_raw(const char* s) {
    if (!s) s = "";
    size_t n = strlen(s);
    char* out = (char*)malloc(n + 1);
    memcpy(out, s, n + 1);
    return out;
}

static const char* pkp_str_concat(const char* a, const char* b) {
    if (!a) a = "";
    if (!b) b = "";
    size_t la = strlen(a), lb = strlen(b);
    char* out = (char*)malloc(la + lb + 1);
    memcpy(out, a, la);
    memcpy(out + la, b, lb + 1);
    return out;
}

static const char* pkp_i32_to_str(int32_t v) {
    char buf[32];
    snprintf(buf, sizeof(buf), "%d", v);
    return pkp_strdup_raw(buf);
}

static const char* pkp_i64_to_str(int64_t v) {
    char buf[32];
    snprintf(buf, sizeof(buf), "%lld", (long long)v);
    return pkp_strdup_raw(buf);
}

static const char* pkp_f64_to_str(double v) {
    char buf[64];
    snprintf(buf, sizeof(buf), "%g", v);
    return pkp_strdup_raw(buf);
}

static const char* pkp_bool_to_str(bool v) {
    return v ? "true" : "false";
}

static const char* pkp_char_to_str(char c) {
    char* out = (char*)malloc(2);
    out[0] = c;
    out[1] = '\0';
    return out;
}

static bool pkp_str_eq(const char* a, const char* b) {
    if (!a) a = "";
    if (!b) b = "";
    return strcmp(a, b) == 0;
}

static int32_t pkp_str_len(const char* a) {
    return a ? (int32_t)strlen(a) : 0;
}

static void pkp_print_raw(const char* s, bool nl) {
    if (!s) s = "";
    if (_pkp_cb && _pkp_cb->on_print) {
        _pkp_cb->on_print(s, nl);
        return;
    }
    if (nl) {
        printf("%s\n", s);
    } else {
        printf("%s", s);
    }
    fflush(stdout);
}

static uint8_t* pkp_mem_alloc(int64_t n) {
    return (uint8_t*)calloc((size_t)(n > 0 ? n : 1), 1);
}

static void pkp_mem_free(void* p) {
    free(p);
}

/* ---- Default Desktop / Terminal UI bridge ---- */
static void _pkp_ui_clear(void) {
    if (_pkp_cb && _pkp_cb->on_clear) _pkp_cb->on_clear();
}
static void _pkp_ui_theme(const char* t) {
    if (_pkp_cb && _pkp_cb->on_theme) { _pkp_cb->on_theme(t); return; }
    printf("[PKP UI Theme: %s]\n", t ? t : "dark");
}
static void _pkp_ui_title(const char* t) {
    if (_pkp_cb && _pkp_cb->on_title) { _pkp_cb->on_title(t); return; }
    printf("=== %s ===\n", t ? t : "");
}
static void _pkp_ui_heading(const char* t) {
    if (_pkp_cb && _pkp_cb->on_heading) { _pkp_cb->on_heading(t); return; }
    printf("\n## %s\n", t ? t : "");
}
static void _pkp_ui_text(const char* t) {
    if (_pkp_cb && _pkp_cb->on_text) { _pkp_cb->on_text(t); return; }
    printf("%s\n", t ? t : "");
}
static void _pkp_ui_stat(const char* label, const char* val) {
    if (_pkp_cb && _pkp_cb->on_stat) { _pkp_cb->on_stat(label, val); return; }
    printf("  [%s]: %s\n", label ? label : "", val ? val : "");
}
static void _pkp_ui_progress(double val, double max_val) {
    if (_pkp_cb && _pkp_cb->on_progress) { _pkp_cb->on_progress(val, max_val); return; }
    int pct = max_val > 0 ? (int)((val / max_val) * 20.0) : 0;
    if (pct < 0) pct = 0;
    if (pct > 20) pct = 20;
    printf("  [");
    for (int i = 0; i < 20; i++) putchar(i < pct ? '#' : '-');
    printf("] %.0f/%.0f\n", val, max_val);
}
static void _pkp_ui_button(const char* label, int32_t cb) {
    if (_pkp_cb && _pkp_cb->on_button) { _pkp_cb->on_button(label, cb); return; }
    printf("  (Button #%d: %s)\n", cb, label ? label : "");
}
static void _pkp_ui_input(const char* ph, int32_t cb) {
    if (_pkp_cb && _pkp_cb->on_input) { _pkp_cb->on_input(ph, cb); return; }
    printf("  [Input #%d: %s]\n", cb, ph ? ph : "");
}
static void _pkp_ui_begin_row(void) { if (_pkp_cb && _pkp_cb->on_begin_row) _pkp_cb->on_begin_row(); }
static void _pkp_ui_end_row(void) { if (_pkp_cb && _pkp_cb->on_end_row) _pkp_cb->on_end_row(); }
static void _pkp_ui_begin_col(void) { if (_pkp_cb && _pkp_cb->on_begin_col) _pkp_cb->on_begin_col(); }
static void _pkp_ui_end_col(void) { if (_pkp_cb && _pkp_cb->on_end_col) _pkp_cb->on_end_col(); }
static void _pkp_ui_begin_card(void) { if (_pkp_cb && _pkp_cb->on_begin_card) _pkp_cb->on_begin_card(); }
static void _pkp_ui_end_card(void) { if (_pkp_cb && _pkp_cb->on_end_card) _pkp_cb->on_end_card(); }
static void _pkp_ui_divider(void) {
    if (_pkp_cb && _pkp_cb->on_divider) { _pkp_cb->on_divider(); return; }
    printf("--------------------------------\n");
}
static void _pkp_ui_start(int32_t render_cb) {
    _pkp_render_fn = render_cb;
    _pkp_ui_clear();
    pkp_ui_dispatch(render_cb);
}

"#,
        );

        // Emit enums
        for ename in &self.checked.enum_order {
            let variants = &self.checked.enums[ename];
            for (vname, val) in variants {
                writeln!(
                    self.src,
                    "#define pkp_e_{}_{} ((int32_t){})",
                    ename, vname, val
                )
                .unwrap();
            }
        }
        self.src.push('\n');

        // Forward-declare structs
        for sname in &self.checked.struct_order {
            writeln!(self.src, "typedef struct pkp_s_{} pkp_s_{};", sname, sname).unwrap();
        }
        self.src.push('\n');

        // Define structs
        for sname in &self.checked.struct_order.clone() {
            let sinfo = self.checked.structs[sname].clone();
            writeln!(self.src, "struct pkp_s_{} {{", sname).unwrap();
            if sinfo.fields.is_empty() {
                writeln!(self.src, "    uint8_t _empty;").unwrap();
            } else {
                for f in &sinfo.fields {
                    let cty = self.c_type(&f.ty);
                    writeln!(self.src, "    {} f_{};", cty, f.name).unwrap();
                }
            }
            writeln!(self.src, "}};").unwrap();
        }
        self.src.push('\n');

        // Define array structs & helpers
        let arrs = self.array_types.clone();
        for elem in &arrs {
            let suf = self.arr_suffix(elem);
            let ecty = self.c_type(elem);
            writeln!(
                self.src,
                "typedef struct {{ {ecty}* data; int32_t len; int32_t cap; }} pkp_arr_{suf};"
            )
            .unwrap();
            writeln!(
                self.src,
                "static pkp_arr_{suf} pkp_arr_{suf}_new(int32_t len) {{ pkp_arr_{suf} a; a.len = len; a.cap = len > 4 ? len : 4; a.data = ({ecty}*)calloc((size_t)a.cap, sizeof({ecty})); return a; }}"
            )
            .unwrap();
            writeln!(
                self.src,
                "static void pkp_arr_{suf}_push(pkp_arr_{suf}* a, {ecty} val) {{ if (a->len >= a->cap) {{ a->cap = a->cap < 4 ? 8 : a->cap * 2; a->data = ({ecty}*)realloc(a->data, (size_t)a->cap * sizeof({ecty})); }} a->data[a->len++] = val; }}"
            )
            .unwrap();
        }
        self.src.push('\n');

        // Emit extern declarations
        for item in &self.checked.program.items {
            if let Item::Extern(ext) = item {
                let sig = &self.checked.funcs[&ext.name];
                let ret = self.c_type(&sig.ret_ty);
                let params: Vec<String> = sig
                    .params
                    .iter()
                    .map(|(n, t)| format!("{} {}", self.c_type(t), n))
                    .collect();
                let plist = if params.is_empty() {
                    "void".to_string()
                } else {
                    params.join(", ")
                };
                writeln!(self.src, "extern {} {}({});", ret, ext.name, plist).unwrap();
            }
        }
        self.src.push('\n');

        // Declare globals
        let mut global_names: Vec<_> = self.checked.globals.keys().cloned().collect();
        global_names.sort();
        for gname in &global_names {
            let gty = self.checked.globals[gname].clone();
            let cty = self.c_type(&gty);
            writeln!(self.src, "static {} pkp_g_{};", cty, gname).unwrap();
        }
        self.src.push('\n');

        // Forward-declare all user functions and struct methods
        for item in &self.checked.program.items {
            match item {
                Item::Func(f) => {
                    let sig = self.checked.funcs[&f.name].clone();
                    let header = self.func_signature(&sig, None);
                    writeln!(self.src, "{};", header).unwrap();
                }
                Item::Struct(s) => {
                    let sinfo = self.checked.structs[&s.name].clone();
                    for m in &s.methods {
                        let sig = sinfo.methods[&m.name].clone();
                        let owner = if sig.is_static {
                            None
                        } else {
                            Some(s.name.as_str())
                        };
                        let header = self.func_signature(&sig, owner);
                        writeln!(self.src, "{};", header).unwrap();
                    }
                }
                _ => {}
            }
        }
        self.src.push('\n');

        // Define user functions and struct methods
        let items = self.checked.program.items.clone();
        for item in &items {
            match item {
                Item::Func(f) => {
                    let sig = self.checked.funcs[&f.name].clone();
                    let header = self.func_signature(&sig, None);
                    writeln!(self.src, "{} {{", header).unwrap();
                    self.indent = 1;
                    self.local_scopes.push(
                        f.params.iter().map(|p| p.name.clone()).collect(),
                    );
                    for s in &f.body {
                        self.emit_stmt(s);
                    }
                    self.local_scopes.pop();
                    self.indent = 0;
                    writeln!(self.src, "}}\n").unwrap();
                }
                Item::Struct(s) => {
                    let sinfo = self.checked.structs[&s.name].clone();
                    for m in &s.methods {
                        let sig = sinfo.methods[&m.name].clone();
                        let owner = if sig.is_static {
                            None
                        } else {
                            Some(s.name.as_str())
                        };
                        let header = self.func_signature(&sig, owner);
                        writeln!(self.src, "{} {{", header).unwrap();
                        self.indent = 1;
                        self.current_struct = owner.map(|o| o.to_string());
                        self.local_scopes.push(
                            m.params.iter().map(|p| p.name.clone()).collect(),
                        );
                        for st in &m.body {
                            self.emit_stmt(st);
                        }
                        self.local_scopes.pop();
                        self.current_struct = None;
                        self.indent = 0;
                        writeln!(self.src, "}}\n").unwrap();
                    }
                }
                _ => {}
            }
        }

        // Emit UI dispatchers
        self.src.push_str("void pkp_ui_dispatch(int32_t callback_id) {\n");
        self.src.push_str("    switch (callback_id) {\n");
        for (idx, fname) in self.checked.ui_callbacks.iter().enumerate() {
            if let Some(sig) = self.checked.funcs.get(fname) {
                if sig.params.is_empty() && sig.ret_ty == Type::Void {
                    writeln!(
                        self.src,
                        "        case {}: {}(); break;",
                        idx + 1,
                        sig.c_name
                    )
                    .unwrap();
                }
            }
        }
        self.src.push_str("        default: break;\n    }\n}\n\n");

        self.src
            .push_str("void pkp_ui_dispatch_str(int32_t callback_id, const char* value) {\n");
        self.src.push_str("    switch (callback_id) {\n");
        for (idx, fname) in self.checked.ui_callbacks.iter().enumerate() {
            if let Some(sig) = self.checked.funcs.get(fname) {
                if sig.params.len() == 1 && sig.params[0].1 == Type::String && sig.ret_ty == Type::Void {
                    writeln!(
                        self.src,
                        "        case {}: {}(value ? value : \"\"); break;",
                        idx + 1,
                        sig.c_name
                    )
                    .unwrap();
                }
            }
        }
        self.src.push_str("        default: break;\n    }\n}\n\n");

        // Emit pkp_main()
        self.src.push_str("void pkp_main(void) {\n");
        self.indent = 1;
        for item in &items {
            match item {
                Item::Global(g) => {
                    if let Some(init) = &g.init {
                        let gty = self.checked.globals[&g.name].clone();
                        let val = self.emit_expr(init);
                        let val = if gty == Type::String && init.resolved_ty != Type::String {
                            self.stringify_expr(&val, &init.resolved_ty)
                        } else {
                            val
                        };
                        self.writeln(&format!("pkp_g_{} = {};", g.name, val));
                    }
                }
                Item::Stmt(s) => self.emit_stmt(s),
                _ => {}
            }
        }
        if let Some(main_sym) = &self.checked.main_func {
            self.writeln(&format!("{}();", main_sym));
        }
        self.indent = 0;
        self.src.push_str("}\n\n");

        // Standalone entry point (guard with PKP_NO_MAIN for iOS/Android shared library builds)
        self.src.push_str(
            r#"#ifndef PKP_NO_MAIN
int main(int argc, char** argv) {
    (void)argc;
    (void)argv;
    pkp_main();
    return 0;
}
#endif
"#,
        );
    }

    fn func_signature(&mut self, sig: &crate::checker::FuncSig, owner: Option<&str>) -> String {
        let ret = self.c_type(&sig.ret_ty);
        let mut params = Vec::new();
        if let Some(sname) = owner {
            params.push(format!("pkp_s_{}* _self", sname));
        }
        for (pname, pty) in &sig.params {
            params.push(format!("{} v_{}", self.c_type(pty), pname));
        }
        let plist = if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        };
        let storage = if sig.is_export { "" } else { "static " };
        format!("{}{} {}({})", storage, ret, sig.c_name, plist)
    }

    fn pad(&self) -> String {
        "    ".repeat(self.indent)
    }

    fn writeln(&mut self, line: &str) {
        let p = self.pad();
        writeln!(self.src, "{}{}", p, line).unwrap();
    }

    fn is_local(&self, name: &str) -> bool {
        self.local_scopes.iter().rev().any(|s| s.contains(name))
    }

    fn var_ref(&self, name: &str) -> String {
        if self.is_local(name) {
            format!("v_{}", name)
        } else {
            format!("pkp_g_{}", name)
        }
    }

    fn emit_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::VarDecl(v) => {
                let ty = match self.resolve_te(&v.ty) {
                    Type::Unknown => v
                        .init
                        .as_ref()
                        .map(|e| e.resolved_ty.clone())
                        .unwrap_or(Type::Int),
                    other => other,
                };
                let cty = self.c_type(&ty);
                if let Some(init) = &v.init {
                    let val = self.emit_expr(init);
                    self.writeln(&format!("{} v_{} = {};", cty, v.name, val));
                } else {
                    self.writeln(&format!("{} v_{} = {{0}};", cty, v.name));
                }
                if let Some(sc) = self.local_scopes.last_mut() {
                    sc.insert(v.name.clone());
                }
            }
            StmtKind::Expr(e) => {
                let s = self.emit_expr(e);
                self.writeln(&format!("{};", s));
            }
            StmtKind::Block(b) | StmtKind::Unsafe(b) => {
                self.writeln("{");
                self.indent += 1;
                self.local_scopes.push(HashSet::new());
                for s in b {
                    self.emit_stmt(s);
                }
                self.local_scopes.pop();
                self.indent -= 1;
                self.writeln("}");
            }
            StmtKind::If {
                cond,
                then_body,
                else_body,
            } => {
                let cs = self.emit_expr(cond);
                self.writeln(&format!("if ({}) {{", cs));
                self.indent += 1;
                self.local_scopes.push(HashSet::new());
                for s in then_body {
                    self.emit_stmt(s);
                }
                self.local_scopes.pop();
                self.indent -= 1;
                if let Some(eb) = else_body {
                    self.writeln("} else {");
                    self.indent += 1;
                    self.local_scopes.push(HashSet::new());
                    for s in eb {
                        self.emit_stmt(s);
                    }
                    self.local_scopes.pop();
                    self.indent -= 1;
                }
                self.writeln("}");
            }
            StmtKind::While { cond, body } => {
                let cs = self.emit_expr(cond);
                self.writeln(&format!("while ({}) {{", cs));
                self.indent += 1;
                self.local_scopes.push(HashSet::new());
                for s in body {
                    self.emit_stmt(s);
                }
                self.local_scopes.pop();
                self.indent -= 1;
                self.writeln("}");
            }
            StmtKind::For {
                init,
                cond,
                step,
                body,
            } => {
                self.writeln("{");
                self.indent += 1;
                self.local_scopes.push(HashSet::new());
                if let Some(i) = init {
                    self.emit_stmt(i);
                }
                let cs = cond
                    .as_ref()
                    .map(|c| self.emit_expr(c))
                    .unwrap_or_else(|| "true".to_string());
                let sts = step
                    .as_ref()
                    .map(|st| self.emit_expr(st))
                    .unwrap_or_default();
                self.writeln(&format!("for (; {}; {}) {{", cs, sts));
                self.indent += 1;
                for s in body {
                    self.emit_stmt(s);
                }
                self.indent -= 1;
                self.writeln("}");
                self.local_scopes.pop();
                self.indent -= 1;
                self.writeln("}");
            }
            StmtKind::Foreach {
                item_name,
                item_ty,
                iterable,
                body,
            } => {
                let arr_s = self.emit_expr(iterable);
                let tmp = self.next_tmp();
                let idx = self.next_tmp();
                if iterable.resolved_ty == Type::String {
                    self.writeln(&format!("const char* {} = {};", tmp, arr_s));
                    self.writeln(&format!("int32_t {}_len = pkp_str_len({});", tmp, tmp));
                    self.writeln(&format!(
                        "for (int32_t {idx} = 0; {idx} < {tmp}_len; {idx}++) {{"
                    ));
                    self.indent += 1;
                    self.local_scopes.push(HashSet::new());
                    self.local_scopes.last_mut().unwrap().insert(item_name.clone());
                    self.writeln(&format!("char v_{} = {}[{}];", item_name, tmp, idx));
                } else {
                    let elem = self.resolve_te(item_ty);
                    let ecty = self.c_type(&elem);
                    let acty = self.arr_c_type(&elem);
                    self.writeln(&format!("{} {} = {};", acty, tmp, arr_s));
                    self.writeln(&format!(
                        "for (int32_t {idx} = 0; {idx} < {tmp}.len; {idx}++) {{"
                    ));
                    self.indent += 1;
                    self.local_scopes.push(HashSet::new());
                    self.local_scopes.last_mut().unwrap().insert(item_name.clone());
                    self.writeln(&format!("{} v_{} = {}.data[{}];", ecty, item_name, tmp, idx));
                }
                for s in body {
                    self.emit_stmt(s);
                }
                self.local_scopes.pop();
                self.indent -= 1;
                self.writeln("}");
            }
            StmtKind::Switch {
                expr,
                cases,
                default,
            } => {
                if expr.resolved_ty == Type::String {
                    let tmp = self.next_tmp();
                    let es = self.emit_expr(expr);
                    self.writeln(&format!("const char* {} = {};", tmp, es));
                    for (i, c) in cases.iter().enumerate() {
                        let cv = self.emit_expr(&c.value);
                        let kw = if i == 0 { "if" } else { "else if" };
                        self.writeln(&format!("{} (pkp_str_eq({}, {})) {{", kw, tmp, cv));
                        self.indent += 1;
                        self.local_scopes.push(HashSet::new());
                        for s in &c.body {
                            if !matches!(s.kind, StmtKind::Break) {
                                self.emit_stmt(s);
                            }
                        }
                        self.local_scopes.pop();
                        self.indent -= 1;
                        self.writeln("}");
                    }
                    if let Some(def) = default {
                        let hdr = if cases.is_empty() { "{" } else { "else {" };
                        self.writeln(hdr);
                        self.indent += 1;
                        self.local_scopes.push(HashSet::new());
                        for s in def {
                            if !matches!(s.kind, StmtKind::Break) {
                                self.emit_stmt(s);
                            }
                        }
                        self.local_scopes.pop();
                        self.indent -= 1;
                        self.writeln("}");
                    }
                } else {
                    let es = self.emit_expr(expr);
                    self.writeln(&format!("switch ({}) {{", es));
                    self.indent += 1;
                    for c in cases {
                        let cv = self.emit_expr(&c.value);
                        self.writeln(&format!("case {}:", cv));
                        self.indent += 1;
                        self.local_scopes.push(HashSet::new());
                        for s in &c.body {
                            self.emit_stmt(s);
                        }
                        self.local_scopes.pop();
                        self.indent -= 1;
                    }
                    if let Some(def) = default {
                        self.writeln("default:");
                        self.indent += 1;
                        self.local_scopes.push(HashSet::new());
                        for s in def {
                            self.emit_stmt(s);
                        }
                        self.local_scopes.pop();
                        self.indent -= 1;
                    }
                    self.indent -= 1;
                    self.writeln("}");
                }
            }
            StmtKind::Return(Some(e)) => {
                let s = self.emit_expr(e);
                self.writeln(&format!("return {};", s));
            }
            StmtKind::Return(None) => self.writeln("return;"),
            StmtKind::Break => self.writeln("break;"),
            StmtKind::Continue => self.writeln("continue;"),
        }
    }

    fn stringify_expr(&self, code: &str, ty: &Type) -> String {
        match ty {
            Type::String => code.to_string(),
            Type::Int | Type::Byte | Type::Enum(_) => format!("pkp_i32_to_str((int32_t)({}))", code),
            Type::Long => format!("pkp_i64_to_str((int64_t)({}))", code),
            Type::Float | Type::Double => format!("pkp_f64_to_str((double)({}))", code),
            Type::Bool => format!("pkp_bool_to_str({})", code),
            Type::Char => format!("pkp_char_to_str({})", code),
            Type::Ptr(_) => format!("pkp_i64_to_str((int64_t)(uintptr_t)({}))", code),
            _ => format!("pkp_i32_to_str((int32_t)({}))", code),
        }
    }

    fn emit_expr(&mut self, expr: &Expr) -> String {
        match &expr.kind {
            ExprKind::IntLit(v, is_long) => {
                if *is_long {
                    format!("((int64_t){}LL)", v)
                } else {
                    format!("((int32_t){})", v)
                }
            }
            ExprKind::DoubleLit(v) => {
                let mut s = format!("{:?}", v);
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    s.push_str(".0");
                }
                s
            }
            ExprKind::FloatLit(v) => {
                let mut s = format!("{:?}", v);
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    s.push_str(".0");
                }
                format!("{}f", s)
            }
            ExprKind::BoolLit(b) => if *b { "true" } else { "false" }.to_string(),
            ExprKind::CharLit(c) => format!("'{}'", escape_c_char(*c)),
            ExprKind::StringLit(s) => format!("\"{}\"", escape_c_str(s)),
            ExprKind::NullLit => "NULL".to_string(),
            ExprKind::InterpString(items) => {
                if items.is_empty() {
                    return "\"\"".to_string();
                }
                let mut acc: Option<String> = None;
                for it in items {
                    let piece = match it {
                        InterpItem::Text(t) => format!("\"{}\"", escape_c_str(t)),
                        InterpItem::Expr(e) => {
                            let es = self.emit_expr(e);
                            self.stringify_expr(&es, &e.resolved_ty)
                        }
                    };
                    acc = Some(match acc {
                        None => piece,
                        Some(prev) => format!("pkp_str_concat({}, {})", prev, piece),
                    });
                }
                acc.unwrap_or_else(|| "\"\"".to_string())
            }
            ExprKind::This => "(*_self)".to_string(),
            ExprKind::Ident(name) => {
                if let Type::FuncRef(fname) = &expr.resolved_ty {
                    let id = self.checked.ui_callback_ids.get(fname).copied().unwrap_or(0);
                    return format!("((int32_t){})", id);
                }
                self.var_ref(name)
            }
            ExprKind::Binary { op, left, right } => {
                if *op == BinOp::Add
                    && (left.resolved_ty == Type::String || right.resolved_ty == Type::String)
                {
                    let ls = self.emit_expr(left);
                    let rs = self.emit_expr(right);
                    let lstr = self.stringify_expr(&ls, &left.resolved_ty);
                    let rstr = self.stringify_expr(&rs, &right.resolved_ty);
                    return format!("pkp_str_concat({}, {})", lstr, rstr);
                }
                if matches!(op, BinOp::Eq | BinOp::Ne)
                    && left.resolved_ty == Type::String
                    && right.resolved_ty == Type::String
                {
                    let ls = self.emit_expr(left);
                    let rs = self.emit_expr(right);
                    return if *op == BinOp::Eq {
                        format!("pkp_str_eq({}, {})", ls, rs)
                    } else {
                        format!("(!pkp_str_eq({}, {}))", ls, rs)
                    };
                }
                let ls = self.emit_expr(left);
                let rs = self.emit_expr(right);
                let sym = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::Div => "/",
                    BinOp::Mod => "%",
                    BinOp::Eq => "==",
                    BinOp::Ne => "!=",
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    BinOp::Ge => ">=",
                    BinOp::And => "&&",
                    BinOp::Or => "||",
                    BinOp::BitAnd => "&",
                    BinOp::BitOr => "|",
                    BinOp::BitXor => "^",
                    BinOp::Shl => "<<",
                    BinOp::Shr => ">>",
                };
                format!("({} {} {})", ls, sym, rs)
            }
            ExprKind::Unary { op, expr: inner } => {
                let s = self.emit_expr(inner);
                match op {
                    UnaryOp::Neg => format!("(-({}))", s),
                    UnaryOp::Not => format!("(!({}))", s),
                    UnaryOp::BitNot => format!("(~({}))", s),
                    UnaryOp::AddrOf => format!("(&({}))", s),
                    UnaryOp::Deref => format!("(*({}))", s),
                }
            }
            ExprKind::PreIncDec { is_inc, target } => {
                let ts = self.emit_expr(target);
                let op = if *is_inc { "++" } else { "--" };
                format!("({}{})", op, ts)
            }
            ExprKind::PostIncDec { is_inc, target } => {
                let ts = self.emit_expr(target);
                let op = if *is_inc { "++" } else { "--" };
                format!("({}{})", ts, op)
            }
            ExprKind::Assign { target, op, value } => {
                let ts = self.emit_expr(target);
                let vs = self.emit_expr(value);
                if *op == AssignOp::AddAssign && target.resolved_ty == Type::String {
                    let rstr = self.stringify_expr(&vs, &value.resolved_ty);
                    return format!("({} = pkp_str_concat({}, {}))", ts, ts, rstr);
                }
                let sym = match op {
                    AssignOp::Assign => "=",
                    AssignOp::AddAssign => "+=",
                    AssignOp::SubAssign => "-=",
                    AssignOp::MulAssign => "*=",
                    AssignOp::DivAssign => "/=",
                    AssignOp::ModAssign => "%=",
                };
                format!("({} {} {})", ts, sym, vs)
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.emit_expr(cond);
                let t = self.emit_expr(then_expr);
                let e = self.emit_expr(else_expr);
                format!("(({}) ? ({}) : ({}))", c, t, e)
            }
            ExprKind::Cast { ty, expr: inner } => {
                let t = self.resolve_te(ty);
                let ct = self.c_type(&t);
                let s = self.emit_expr(inner);
                format!("(({})({}))", ct, s)
            }
            ExprKind::SizeOf(ty) => {
                let t = self.resolve_te(ty);
                let ct = self.c_type(&t);
                format!("((int32_t)sizeof({}))", ct)
            }
            ExprKind::ArrayLit(elems) => {
                let elem_ty = match &expr.resolved_ty {
                    Type::Array(inner) => inner.as_ref().clone(),
                    _ => Type::Int,
                };
                let acty = self.arr_c_type(&elem_ty);
                let suf = self.arr_suffix(&elem_ty);
                let mut parts = Vec::new();
                for e in elems {
                    parts.push(self.emit_expr(e));
                }
                // GNU/Clang statement expression or compound literal builder
                let mut s = format!("({{ {acty} _a = pkp_arr_{suf}_new({}); _a.len = 0; ", elems.len().max(4));
                for p in parts {
                    write!(s, "pkp_arr_{suf}_push(&_a, {}); ", p).unwrap();
                }
                s.push_str("_a; })");
                s
            }
            ExprKind::NewArray { elem_ty, len } => {
                let et = self.resolve_te(elem_ty);
                let suf = self.arr_suffix(&et);
                let ls = self.emit_expr(len);
                format!("pkp_arr_{suf}_new({})", ls)
            }
            ExprKind::NewStruct { name, fields, args } => {
                let sinfo = self.checked.structs[name].clone();
                if !args.is_empty() {
                    let vals: Vec<String> = args.iter().map(|a| self.emit_expr(a)).collect();
                    format!("((pkp_s_{}){{ {} }})", name, vals.join(", "))
                } else if fields.is_empty() {
                    format!("((pkp_s_{}){{0}})", name)
                } else {
                    let mut inits = Vec::new();
                    for (fname, fexpr) in fields {
                        let fv = self.emit_expr(fexpr);
                        inits.push(format!(".f_{} = {}", fname, fv));
                    }
                    let _ = sinfo;
                    format!("((pkp_s_{}){{ {} }})", name, inits.join(", "))
                }
            }
            ExprKind::Index { target, index } => {
                let ts = self.emit_expr(target);
                let is = self.emit_expr(index);
                match &target.resolved_ty {
                    Type::Array(_) => format!("{}.data[{}]", ts, is),
                    _ => format!("{}[{}]", ts, is),
                }
            }
            ExprKind::Field { target, name } => {
                if let ExprKind::Ident(base) = &target.kind {
                    if !self.is_local(base) && !self.checked.globals.contains_key(base) {
                        if self.checked.enums.contains_key(base) {
                            return format!("pkp_e_{}_{}", base, name);
                        }
                    }
                }
                let ts = self.emit_expr(target);
                match &target.resolved_ty {
                    Type::Array(_) if name == "Length" => format!("{}.len", ts),
                    Type::String if name == "Length" => format!("pkp_str_len({})", ts),
                    Type::Ptr(_) => format!("({})->f_{}", ts, name),
                    _ => match &target.kind {
                        ExprKind::This => format!("_self->f_{}", name),
                        _ => format!("({}).f_{}", ts, name),
                    },
                }
            }
            ExprKind::Call { callee, args } => self.emit_call(callee, args),
        }
    }

    fn emit_call(&mut self, callee: &Expr, args: &[Expr]) -> String {
        // Namespace / method calls
        if let ExprKind::Field { target, name } = &callee.kind {
            if let ExprKind::Ident(ns) = &target.kind {
                if !self.is_local(ns) && !self.checked.globals.contains_key(ns) {
                    match ns.as_str() {
                        "Console" => {
                            let nl = name == "WriteLine";
                            if args.is_empty() {
                                return format!("pkp_print_raw(\"\", {})", nl);
                            }
                            let a = self.emit_expr(&args[0]);
                            let s = self.stringify_expr(&a, &args[0].resolved_ty);
                            return format!("pkp_print_raw({}, {})", s, nl);
                        }
                        "Math" => {
                            let ev: Vec<String> = args.iter().map(|a| self.emit_expr(a)).collect();
                            return match name.as_str() {
                                "Sqrt" => format!("sqrt((double)({}))", ev[0]),
                                "Abs" => {
                                    if args[0].resolved_ty == Type::Int {
                                        format!("abs({})", ev[0])
                                    } else {
                                        format!("fabs((double)({}))", ev[0])
                                    }
                                }
                                "Min" => format!("fmin((double)({}), (double)({}))", ev[0], ev[1]),
                                "Max" => format!("fmax((double)({}), (double)({}))", ev[0], ev[1]),
                                "Floor" => format!("floor((double)({}))", ev[0]),
                                "Ceil" => format!("ceil((double)({}))", ev[0]),
                                "Pow" => format!("pow((double)({}), (double)({}))", ev[0], ev[1]),
                                "Sin" => format!("sin((double)({}))", ev[0]),
                                "Cos" => format!("cos((double)({}))", ev[0]),
                                _ => "0.0".to_string(),
                            };
                        }
                        "Memory" => {
                            let ev: Vec<String> = args.iter().map(|a| self.emit_expr(a)).collect();
                            return match name.as_str() {
                                "Alloc" => format!("pkp_mem_alloc((int64_t)({}))", ev[0]),
                                "Free" => format!("pkp_mem_free({})", ev[0]),
                                "ReadByte" => format!("((uint8_t*)({}))[{}]", ev[0], ev[1]),
                                "WriteByte" => {
                                    format!("(((uint8_t*)({}))[{}] = (uint8_t)({}))", ev[0], ev[1], ev[2])
                                }
                                _ => "0".to_string(),
                            };
                        }
                        "UI" => {
                            let ev: Vec<String> = args.iter().map(|a| self.emit_expr(a)).collect();
                            return match name.as_str() {
                                "Clear" => "_pkp_ui_clear()".to_string(),
                                "Theme" => format!("_pkp_ui_theme({})", ev[0]),
                                "Title" => format!("_pkp_ui_title({})", ev[0]),
                                "Heading" => format!("_pkp_ui_heading({})", ev[0]),
                                "Text" => format!("_pkp_ui_text({})", ev[0]),
                                "Stat" => {
                                    let v = self.stringify_expr(&ev[1], &args[1].resolved_ty);
                                    format!("_pkp_ui_stat({}, {})", ev[0], v)
                                }
                                "Progress" => {
                                    format!("_pkp_ui_progress((double)({}), (double)({}))", ev[0], ev[1])
                                }
                                "Button" => format!("_pkp_ui_button({}, {})", ev[0], ev[1]),
                                "Input" => format!("_pkp_ui_input({}, {})", ev[0], ev[1]),
                                "BeginRow" => "_pkp_ui_begin_row()".to_string(),
                                "EndRow" => "_pkp_ui_end_row()".to_string(),
                                "BeginCol" => "_pkp_ui_begin_col()".to_string(),
                                "EndCol" => "_pkp_ui_end_col()".to_string(),
                                "BeginCard" => "_pkp_ui_begin_card()".to_string(),
                                "EndCard" => "_pkp_ui_end_card()".to_string(),
                                "Divider" => "_pkp_ui_divider()".to_string(),
                                "Start" => format!("_pkp_ui_start({})", ev[0]),
                                _ => "((void)0)".to_string(),
                            };
                        }
                        sname if self.checked.structs.contains_key(sname) => {
                            let sinfo = &self.checked.structs[sname];
                            if let Some(sig) = sinfo.methods.get(name) {
                                let ev: Vec<String> = args.iter().map(|a| self.emit_expr(a)).collect();
                                return format!("{}({})", sig.c_name, ev.join(", "));
                            }
                        }
                        _ => {}
                    }
                }
            }

            // Instance method / arr.Add
            match &target.resolved_ty {
                Type::Array(elem) if name == "Add" => {
                    let suf = self.arr_suffix(elem);
                    let ts = self.emit_expr(target);
                    let vs = self.emit_expr(&args[0]);
                    return format!("pkp_arr_{suf}_push(&({}), {})", ts, vs);
                }
                Type::Struct(sname) => {
                    let sinfo: StructInfo = self.checked.structs[sname].clone();
                    let sig = sinfo.methods[name].clone();
                    let mut ev = Vec::new();
                    if !sig.is_static {
                        let ptr = match &target.kind {
                            ExprKind::This => "_self".to_string(),
                            _ => {
                                let ts = self.emit_expr(target);
                                format!("&({})", ts)
                            }
                        };
                        ev.push(ptr);
                    }
                    for a in args {
                        ev.push(self.emit_expr(a));
                    }
                    return format!("{}({})", sig.c_name, ev.join(", "));
                }
                Type::Ptr(inner) => {
                    if let Type::Struct(sname) = inner.as_ref() {
                        let sinfo: StructInfo = self.checked.structs[sname].clone();
                        let sig = sinfo.methods[name].clone();
                        let mut ev = vec![self.emit_expr(target)];
                        for a in args {
                            ev.push(self.emit_expr(a));
                        }
                        return format!("{}({})", sig.c_name, ev.join(", "));
                    }
                }
                _ => {}
            }
        }

        if let ExprKind::Ident(fname) = &callee.kind {
            if fname == "print" || fname == "println" {
                if args.is_empty() {
                    return "pkp_print_raw(\"\", true)".to_string();
                }
                let a = self.emit_expr(&args[0]);
                let s = self.stringify_expr(&a, &args[0].resolved_ty);
                return format!("pkp_print_raw({}, true)", s);
            }
            if let Some(sig) = self.checked.funcs.get(fname) {
                let ev: Vec<String> = args.iter().map(|a| self.emit_expr(a)).collect();
                return format!("{}({})", sig.c_name, ev.join(", "));
            }
        }

        "0".to_string()
    }
}

fn escape_c_str(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
    out
}

fn escape_c_char(c: char) -> String {
    match c {
        '\\' => "\\\\".to_string(),
        '\'' => "\\'".to_string(),
        '\n' => "\\n".to_string(),
        '\r' => "\\r".to_string(),
        '\t' => "\\t".to_string(),
        '\0' => "\\0".to_string(),
        other => other.to_string(),
    }
}

#[allow(dead_code)]
fn _keep(_: HashMap<String, String>) {}
