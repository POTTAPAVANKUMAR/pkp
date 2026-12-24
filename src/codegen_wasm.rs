use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::checker::CheckedProgram;

// WebAssembly value types
const VAL_I32: u8 = 0x7F;
const VAL_I64: u8 = 0x7E;
const VAL_F32: u8 = 0x7D;
const VAL_F64: u8 = 0x7C;
const BLOCK_VOID: u8 = 0x40;

pub fn generate_wasm(checked: &CheckedProgram) -> Vec<u8> {
    let mut enc = WasmGen::new(checked);
    enc.build()
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FuncType {
    params: Vec<u8>,
    results: Vec<u8>,
}

struct ImportDef {
    name: &'static str,
    ty: FuncType,
}

#[derive(Clone)]
struct LocalVar {
    idx: u32,
    ty: Type,
    in_mem: bool, // true if allocated in shadow stack (address-taken or struct value)
}

#[derive(Clone)]
struct LoopFrame {
    break_depth: u32,
    cont_depth: u32,
}

struct BodyBuf {
    code: Vec<u8>,
    locals: Vec<u8>, // extra locals beyond params
    param_count: u32,
    block_depth: u32,
    loops: Vec<LoopFrame>,
    vars: Vec<HashMap<String, LocalVar>>,
    saved_sp_local: Option<u32>,
    current_struct: Option<String>,
    self_local: Option<u32>,
    uses_sp: bool,
}

impl BodyBuf {
    fn new(params: &[u8]) -> Self {
        Self {
            code: Vec::new(),
            locals: Vec::new(),
            param_count: params.len() as u32,
            block_depth: 0,
            loops: Vec::new(),
            vars: vec![HashMap::new()],
            saved_sp_local: None,
            current_struct: None,
            self_local: None,
            uses_sp: false,
        }
    }

    fn alloc_local(&mut self, vty: u8) -> u32 {
        let idx = self.param_count + self.locals.len() as u32;
        self.locals.push(vty);
        idx
    }

    fn op(&mut self, b: u8) {
        self.code.push(b);
    }

    fn op_u32(&mut self, op: u8, val: u32) {
        self.code.push(op);
        leb_u32(&mut self.code, val);
    }

    fn i32_const(&mut self, v: i32) {
        self.code.push(0x41);
        leb_i32(&mut self.code, v);
    }

    fn i64_const(&mut self, v: i64) {
        self.code.push(0x42);
        leb_i64(&mut self.code, v);
    }

    fn f32_const(&mut self, v: f32) {
        self.code.push(0x43);
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn f64_const(&mut self, v: f64) {
        self.code.push(0x44);
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn mem_op(&mut self, op: u8, align: u32, offset: u32) {
        self.code.push(op);
        leb_u32(&mut self.code, align);
        leb_u32(&mut self.code, offset);
    }

    fn lookup(&self, name: &str) -> Option<LocalVar> {
        for scope in self.vars.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v.clone());
            }
        }
        None
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        // Run-length encode locals
        let mut groups: Vec<(u32, u8)> = Vec::new();
        for &t in &self.locals {
            if let Some(last) = groups.last_mut() {
                if last.1 == t {
                    last.0 += 1;
                    continue;
                }
            }
            groups.push((1, t));
        }
        leb_u32(&mut out, groups.len() as u32);
        for (count, ty) in groups {
            leb_u32(&mut out, count);
            out.push(ty);
        }
        out.extend_from_slice(&self.code);
        out.push(0x0B); // end
        out
    }
}

struct WasmGen<'a> {
    checked: &'a CheckedProgram,
    types: Vec<FuncType>,
    type_map: HashMap<FuncType, u32>,
    imports: Vec<ImportDef>,
    import_map: HashMap<&'static str, u32>,
    // String data section (starts at offset 1024)
    data_bytes: Vec<u8>,
    string_map: HashMap<String, u32>,
    // Globals: 0 = heap_ptr, 1 = sp, 2.. = user globals
    global_types: Vec<(u8, bool)>,
    global_init_exprs: Vec<Vec<u8>>,
    global_idx: HashMap<String, u32>,
    global_mem_addr: HashMap<String, u32>,
    global_var_types: HashMap<String, Type>,
    // Functions: imports first, then helpers, then user funcs, then dispatchers + pkp_main
    func_type_indices: Vec<u32>,
    func_bodies: Vec<Vec<u8>>,
    func_idx: HashMap<String, u32>, // key: c_name or helper name
    exports: Vec<(String, u8, u32)>,
    // Helper indices
    fn_alloc: u32,
    fn_memcpy: u32,
    fn_arr_new: u32,
    fn_arr_grow: u32,
    fn_main: u32,
    fn_ui_dispatch: u32,
    fn_ui_dispatch_str: u32,
    render_cb_global: Option<u32>,
}

impl<'a> WasmGen<'a> {
    fn new(checked: &'a CheckedProgram) -> Self {
        Self {
            checked,
            types: Vec::new(),
            type_map: HashMap::new(),
            imports: Vec::new(),
            import_map: HashMap::new(),
            data_bytes: Vec::new(),
            string_map: HashMap::new(),
            global_types: Vec::new(),
            global_init_exprs: Vec::new(),
            global_idx: HashMap::new(),
            global_mem_addr: HashMap::new(),
            global_var_types: HashMap::new(),
            func_type_indices: Vec::new(),
            func_bodies: Vec::new(),
            func_idx: HashMap::new(),
            exports: Vec::new(),
            fn_alloc: 0,
            fn_memcpy: 0,
            fn_arr_new: 0,
            fn_arr_grow: 0,
            fn_main: 0,
            fn_ui_dispatch: 0,
            fn_ui_dispatch_str: 0,
            render_cb_global: None,
        }
    }

    fn intern_type(&mut self, params: Vec<u8>, results: Vec<u8>) -> u32 {
        let ft = FuncType { params, results };
        if let Some(&idx) = self.type_map.get(&ft) {
            idx
        } else {
            let idx = self.types.len() as u32;
            self.types.push(ft.clone());
            self.type_map.insert(ft, idx);
            idx
        }
    }

    fn add_import(&mut self, name: &'static str, params: Vec<u8>, results: Vec<u8>) -> u32 {
        let _ = self.intern_type(params.clone(), results.clone());
        let idx = self.imports.len() as u32;
        self.imports.push(ImportDef {
            name,
            ty: FuncType { params, results },
        });
        self.import_map.insert(name, idx);
        idx
    }

    fn intern_string(&mut self, s: &str) -> u32 {
        if let Some(&addr) = self.string_map.get(s) {
            return addr;
        }
        let addr = 1024 + self.data_bytes.len() as u32;
        self.data_bytes.extend_from_slice(s.as_bytes());
        self.data_bytes.push(0); // null terminator
        self.string_map.insert(s.to_string(), addr);
        addr
    }

    fn wasm_val_type(&self, ty: &Type) -> u8 {
        match ty {
            Type::Long => VAL_I64,
            Type::Float => VAL_F32,
            Type::Double => VAL_F64,
            _ => VAL_I32,
        }
    }

    fn type_size(&self, ty: &Type) -> usize {
        match ty {
            Type::Void => 0,
            Type::Bool | Type::Byte | Type::Char => 1,
            Type::Int | Type::Float | Type::Enum(_) | Type::String | Type::Ptr(_) | Type::Array(_) | Type::FuncRef(_) | Type::Null => 4,
            Type::Long | Type::Double => 8,
            Type::Struct(name) => self
                .checked
                .structs
                .get(name)
                .map(|s| s.byte_size)
                .unwrap_or(8),
            Type::Unknown => 4,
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

    fn register_imports(&mut self) {
        self.add_import("print_str", vec![VAL_I32, VAL_I32], vec![]);
        self.add_import("print_i32", vec![VAL_I32, VAL_I32], vec![]);
        self.add_import("print_i64", vec![VAL_I64, VAL_I32], vec![]);
        self.add_import("print_f64", vec![VAL_F64, VAL_I32], vec![]);
        self.add_import("print_bool", vec![VAL_I32, VAL_I32], vec![]);
        self.add_import("str_concat", vec![VAL_I32, VAL_I32], vec![VAL_I32]);
        self.add_import("str_from_i32", vec![VAL_I32], vec![VAL_I32]);
        self.add_import("str_from_i64", vec![VAL_I64], vec![VAL_I32]);
        self.add_import("str_from_f64", vec![VAL_F64], vec![VAL_I32]);
        self.add_import("str_from_bool", vec![VAL_I32], vec![VAL_I32]);
        self.add_import("str_from_char", vec![VAL_I32], vec![VAL_I32]);
        self.add_import("str_len", vec![VAL_I32], vec![VAL_I32]);
        self.add_import("str_eq", vec![VAL_I32, VAL_I32], vec![VAL_I32]);
        self.add_import("math_pow", vec![VAL_F64, VAL_F64], vec![VAL_F64]);
        self.add_import("math_sin", vec![VAL_F64], vec![VAL_F64]);
        self.add_import("math_cos", vec![VAL_F64], vec![VAL_F64]);
        self.add_import("ui_clear", vec![], vec![]);
        self.add_import("ui_theme", vec![VAL_I32], vec![]);
        self.add_import("ui_title", vec![VAL_I32], vec![]);
        self.add_import("ui_heading", vec![VAL_I32], vec![]);
        self.add_import("ui_text", vec![VAL_I32], vec![]);
        self.add_import("ui_stat", vec![VAL_I32, VAL_I32], vec![]);
        self.add_import("ui_progress", vec![VAL_F64, VAL_F64], vec![]);
        self.add_import("ui_button", vec![VAL_I32, VAL_I32], vec![]);
        self.add_import("ui_input", vec![VAL_I32, VAL_I32], vec![]);
        self.add_import("ui_begin_row", vec![], vec![]);
        self.add_import("ui_end_row", vec![], vec![]);
        self.add_import("ui_begin_col", vec![], vec![]);
        self.add_import("ui_end_col", vec![], vec![]);
        self.add_import("ui_begin_card", vec![], vec![]);
        self.add_import("ui_end_card", vec![], vec![]);
        self.add_import("ui_divider", vec![], vec![]);
    }

    fn reserve_func(&mut self, key: String, params: Vec<u8>, results: Vec<u8>) -> u32 {
        let tidx = self.intern_type(params, results);
        let fidx = self.imports.len() as u32 + self.func_type_indices.len() as u32;
        self.func_type_indices.push(tidx);
        self.func_bodies.push(Vec::new());
        self.func_idx.insert(key, fidx);
        fidx
    }

    fn set_body(&mut self, fidx: u32, body: Vec<u8>) {
        let local_idx = (fidx - self.imports.len() as u32) as usize;
        self.func_bodies[local_idx] = body;
    }

    fn build(&mut self) -> Vec<u8> {
        self.register_imports();
        // Reserve empty string at start
        self.intern_string("");

        // Reserve globals 0 (heap_ptr) and 1 (sp) — init exprs finalized after strings are interned!
        self.global_types.push((VAL_I32, true));
        self.global_init_exprs.push(vec![]);
        self.global_types.push((VAL_I32, true));
        self.global_init_exprs.push(vec![]);

        // Global 2: render callback id
        let rc = self.global_types.len() as u32;
        self.global_types.push((VAL_I32, true));
        self.global_init_exprs.push(const_init_i32(0));
        self.render_cb_global = Some(rc);

        // Scan all items for address-taken names so globals whose address is taken live in linear memory
        let mut all_addr_taken = HashSet::new();
        for item in &self.checked.program.items {
            match item {
                Item::Global(g) => {
                    if let Some(e) = &g.init {
                        Self::scan_addr_expr(e, &mut all_addr_taken);
                    }
                }
                Item::Stmt(s) => {
                    Self::collect_addr_taken_and_structs(&[s.clone()], &mut all_addr_taken);
                }
                Item::Func(f) => {
                    Self::collect_addr_taken_and_structs(&f.body, &mut all_addr_taken);
                }
                Item::Struct(s) => {
                    for m in &s.methods {
                        Self::collect_addr_taken_and_structs(&m.body, &mut all_addr_taken);
                    }
                }
                _ => {}
            }
        }

        // User globals
        let mut gnames: Vec<_> = self.checked.globals.keys().cloned().collect();
        gnames.sort();
        for gname in gnames {
            let gty = self.checked.globals[&gname].clone();
            if all_addr_taken.contains(&gname) {
                while self.data_bytes.len() % 8 != 0 {
                    self.data_bytes.push(0);
                }
                let addr = 1024 + self.data_bytes.len() as u32;
                let sz = self.type_size(&gty).max(4);
                let aligned = (sz + 7) & !7;
                self.data_bytes.resize(self.data_bytes.len() + aligned, 0);
                self.global_mem_addr.insert(gname.clone(), addr);
                self.global_var_types.insert(gname, gty);
                continue;
            }
            let vty = self.wasm_val_type(&gty);
            let idx = self.global_types.len() as u32;
            self.global_types.push((vty, true));
            self.global_init_exprs.push(match vty {
                VAL_I64 => const_init_i64(0),
                VAL_F32 => const_init_f32(0.0),
                VAL_F64 => const_init_f64(0.0),
                _ => const_init_i32(0),
            });
            self.global_idx.insert(gname.clone(), idx);
            self.global_var_types.insert(gname, gty);
        }

        // Reserve helper functions
        self.fn_alloc = self.reserve_func("__pkp_alloc".into(), vec![VAL_I32], vec![VAL_I32]);
        self.fn_memcpy = self.reserve_func("__pkp_memcpy".into(), vec![VAL_I32, VAL_I32, VAL_I32], vec![]);
        self.fn_arr_new = self.reserve_func("__pkp_arr_new".into(), vec![VAL_I32, VAL_I32], vec![VAL_I32]);
        self.fn_arr_grow = self.reserve_func("__pkp_arr_grow".into(), vec![VAL_I32, VAL_I32], vec![VAL_I32]);

        // Reserve user functions & struct methods
        for item in &self.checked.program.items.clone() {
            match item {
                Item::Func(f) => {
                    let sig = self.checked.funcs[&f.name].clone();
                    let params: Vec<u8> = sig.params.iter().map(|(_, t)| self.wasm_val_type(t)).collect();
                    let results = if sig.ret_ty == Type::Void {
                        vec![]
                    } else {
                        vec![self.wasm_val_type(&sig.ret_ty)]
                    };
                    let fidx = self.reserve_func(sig.c_name.clone(), params, results);
                    if sig.is_export {
                        self.exports.push((sig.name.clone(), 0x00, fidx));
                    }
                }
                Item::Struct(s) => {
                    let sinfo = self.checked.structs[&s.name].clone();
                    for m in &s.methods {
                        let sig = sinfo.methods[&m.name].clone();
                        let mut params = Vec::new();
                        if !sig.is_static {
                            params.push(VAL_I32); // _self ptr
                        }
                        for (_, t) in &sig.params {
                            params.push(self.wasm_val_type(t));
                        }
                        let results = if sig.ret_ty == Type::Void {
                            vec![]
                        } else {
                            vec![self.wasm_val_type(&sig.ret_ty)]
                        };
                        self.reserve_func(sig.c_name.clone(), params, results);
                    }
                }
                _ => {}
            }
        }

        // Reserve runtime dispatchers & entry point
        self.fn_ui_dispatch = self.reserve_func("pkp_ui_dispatch".into(), vec![VAL_I32], vec![]);
        self.fn_ui_dispatch_str = self.reserve_func("pkp_ui_dispatch_str".into(), vec![VAL_I32, VAL_I32], vec![]);
        self.fn_main = self.reserve_func("pkp_main".into(), vec![], vec![]);

        // Emit helper function bodies
        self.emit_helpers();

        // Emit user function bodies
        let items = self.checked.program.items.clone();
        for item in &items {
            match item {
                Item::Func(f) => {
                    let sig = self.checked.funcs[&f.name].clone();
                    let fidx = self.func_idx[&sig.c_name];
                    let body = self.compile_func(f, None);
                    self.set_body(fidx, body);
                }
                Item::Struct(s) => {
                    let sinfo = self.checked.structs[&s.name].clone();
                    for m in &s.methods {
                        let sig = sinfo.methods[&m.name].clone();
                        let fidx = self.func_idx[&sig.c_name];
                        let owner = if sig.is_static { None } else { Some(s.name.as_str()) };
                        let body = self.compile_func(m, owner);
                        self.set_body(fidx, body);
                    }
                }
                _ => {}
            }
        }

        // Emit UI dispatchers
        self.emit_ui_dispatchers();

        // Emit pkp_main
        self.emit_main(&items);

        // Finalize stack_base and heap_base after all static strings are interned!
        let data_end = 1024 + self.data_bytes.len() as u32;
        let stack_base = (data_end + 15) & !15;
        let heap_base = stack_base + 131_072; // 128 KiB shadow stack
        self.global_init_exprs[0] = const_init_i32(heap_base as i32);
        self.global_init_exprs[1] = const_init_i32(stack_base as i32);

        // Exports
        self.exports.push(("memory".into(), 0x02, 0));
        self.exports.push(("pkp_alloc".into(), 0x00, self.fn_alloc));
        self.exports.push(("pkp_main".into(), 0x00, self.fn_main));
        self.exports.push(("pkp_ui_dispatch".into(), 0x00, self.fn_ui_dispatch));
        self.exports.push(("pkp_ui_dispatch_str".into(), 0x00, self.fn_ui_dispatch_str));

        self.encode_module()
    }

    fn emit_helpers(&mut self) {
        // __pkp_alloc(size: i32) -> i32
        {
            let mut b = BodyBuf::new(&[VAL_I32]);
            let aligned = b.alloc_local(VAL_I32);
            let ptr = b.alloc_local(VAL_I32);
            let next = b.alloc_local(VAL_I32);
            // aligned = (size + 7) & !7; if (aligned == 0) aligned = 8
            b.op_u32(0x20, 0);
            b.i32_const(7);
            b.op(0x6A);
            b.i32_const(!7);
            b.op(0x71);
            b.op_u32(0x21, aligned);
            // ptr = global.get 0
            b.op_u32(0x23, 0);
            b.op_u32(0x21, ptr);
            // next = ptr + aligned
            b.op_u32(0x20, ptr);
            b.op_u32(0x20, aligned);
            b.op(0x6A);
            b.op_u32(0x21, next);
            // if (next > (memory.size << 16)) { memory.grow(((next - cur) + 65535) >> 16); drop; }
            b.op_u32(0x20, next);
            b.op_u32(0x3F, 0); // memory.size
            b.i32_const(16);
            b.op(0x74); // shl
            b.op(0x4B); // i32.gt_u
            b.op(0x04);
            b.op(BLOCK_VOID);
            b.op_u32(0x20, next);
            b.op_u32(0x3F, 0);
            b.i32_const(16);
            b.op(0x74);
            b.op(0x6B); // sub
            b.i32_const(65535);
            b.op(0x6A);
            b.i32_const(16);
            b.op(0x76); // shr_u
            b.i32_const(1);
            b.op(0x6A); // +1 extra page margin
            b.op_u32(0x40, 0); // memory.grow
            b.op(0x1A); // drop
            b.op(0x0B); // end if
            b.op_u32(0x20, next);
            b.op_u32(0x24, 0); // global.set 0
            b.op_u32(0x20, ptr);
            self.set_body(self.fn_alloc, b.encode());
        }

        // __pkp_memcpy(dst: i32, src: i32, n: i32)
        {
            let mut b = BodyBuf::new(&[VAL_I32, VAL_I32, VAL_I32]);
            let i = b.alloc_local(VAL_I32);
            b.i32_const(0);
            b.op_u32(0x21, i);
            b.op(0x02); b.op(BLOCK_VOID);
            b.op(0x03); b.op(BLOCK_VOID);
            b.op_u32(0x20, i);
            b.op_u32(0x20, 2); // n
            b.op(0x4F); // i32.ge_u
            b.op(0x0D); b.op(1); // br_if break
            b.op_u32(0x20, 0);
            b.op_u32(0x20, i);
            b.op(0x6A);
            b.op_u32(0x20, 1);
            b.op_u32(0x20, i);
            b.op(0x6A);
            b.mem_op(0x2D, 0, 0); // i32.load8_u
            b.mem_op(0x3A, 0, 0); // i32.store8
            b.op_u32(0x20, i);
            b.i32_const(1);
            b.op(0x6A);
            b.op_u32(0x21, i);
            b.op(0x0C); b.op(0); // br loop
            b.op(0x0B); b.op(0x0B);
            self.set_body(self.fn_memcpy, b.encode());
        }

        // __pkp_arr_new(len: i32, elem_size: i32) -> i32 (header { data:0, len:4, cap:8 })
        {
            let mut b = BodyBuf::new(&[VAL_I32, VAL_I32]);
            let cap = b.alloc_local(VAL_I32);
            let hdr = b.alloc_local(VAL_I32);
            let data = b.alloc_local(VAL_I32);
            // cap = len > 4 ? len : 4
            b.op_u32(0x20, 0);
            b.i32_const(4);
            b.op(0x4A); // i32.gt_s
            b.op(0x04); b.op(VAL_I32);
            b.op_u32(0x20, 0);
            b.op(0x05);
            b.i32_const(4);
            b.op(0x0B);
            b.op_u32(0x21, cap);
            // hdr = alloc(12)
            b.i32_const(12);
            b.op_u32(0x10, self.fn_alloc);
            b.op_u32(0x21, hdr);
            // data = alloc(cap * elem_size)
            b.op_u32(0x20, cap);
            b.op_u32(0x20, 1);
            b.op(0x6C); // mul
            b.op_u32(0x10, self.fn_alloc);
            b.op_u32(0x21, data);
            // hdr[0] = data, hdr[4] = len, hdr[8] = cap
            b.op_u32(0x20, hdr); b.op_u32(0x20, data); b.mem_op(0x36, 2, 0);
            b.op_u32(0x20, hdr); b.op_u32(0x20, 0); b.mem_op(0x36, 2, 4);
            b.op_u32(0x20, hdr); b.op_u32(0x20, cap); b.mem_op(0x36, 2, 8);
            b.op_u32(0x20, hdr);
            self.set_body(self.fn_arr_new, b.encode());
        }

        // __pkp_arr_grow(hdr: i32, elem_size: i32) -> i32 (returns pointer to new element slot, bumps len)
        {
            let mut b = BodyBuf::new(&[VAL_I32, VAL_I32]);
            let data = b.alloc_local(VAL_I32);
            let len = b.alloc_local(VAL_I32);
            let cap = b.alloc_local(VAL_I32);
            let ncap = b.alloc_local(VAL_I32);
            let ndata = b.alloc_local(VAL_I32);
            b.op_u32(0x20, 0); b.mem_op(0x28, 2, 0); b.op_u32(0x21, data);
            b.op_u32(0x20, 0); b.mem_op(0x28, 2, 4); b.op_u32(0x21, len);
            b.op_u32(0x20, 0); b.mem_op(0x28, 2, 8); b.op_u32(0x21, cap);
            // if (len >= cap) { ncap = cap * 2; ndata = alloc(ncap * elem_size); memcpy(ndata, data, len * elem_size); ... }
            b.op_u32(0x20, len);
            b.op_u32(0x20, cap);
            b.op(0x4E); // i32.ge_s is 0x4E! (Note: 0x4E = i32.ge_s, 0x4F = i32.ge_u)
            b.op(0x04); b.op(BLOCK_VOID);
            b.op_u32(0x20, cap); b.i32_const(2); b.op(0x6C); b.op_u32(0x21, ncap);
            b.op_u32(0x20, ncap); b.op_u32(0x20, 1); b.op(0x6C); b.op_u32(0x10, self.fn_alloc); b.op_u32(0x21, ndata);
            b.op_u32(0x20, ndata); b.op_u32(0x20, data); b.op_u32(0x20, len); b.op_u32(0x20, 1); b.op(0x6C); b.op_u32(0x10, self.fn_memcpy);
            b.op_u32(0x20, 0); b.op_u32(0x20, ndata); b.mem_op(0x36, 2, 0);
            b.op_u32(0x20, 0); b.op_u32(0x20, ncap); b.mem_op(0x36, 2, 8);
            b.op_u32(0x20, ndata); b.op_u32(0x21, data);
            b.op(0x0B); // end if
            // hdr.len = len + 1
            b.op_u32(0x20, 0); b.op_u32(0x20, len); b.i32_const(1); b.op(0x6A); b.mem_op(0x36, 2, 4);
            // return data + len * elem_size
            b.op_u32(0x20, data); b.op_u32(0x20, len); b.op_u32(0x20, 1); b.op(0x6C); b.op(0x6A);
            self.set_body(self.fn_arr_grow, b.encode());
        }
    }

    fn collect_addr_taken_and_structs(stmts: &[Stmt], out: &mut HashSet<String>) {
        for s in stmts {
            match &s.kind {
                StmtKind::VarDecl(v) => {
                    if let Some(e) = &v.init {
                        Self::scan_addr_expr(e, out);
                    }
                }
                StmtKind::Expr(e) => Self::scan_addr_expr(e, out),
                StmtKind::Block(b) | StmtKind::Unsafe(b) => {
                    Self::collect_addr_taken_and_structs(b, out);
                }
                StmtKind::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    Self::scan_addr_expr(cond, out);
                    Self::collect_addr_taken_and_structs(then_body, out);
                    if let Some(eb) = else_body {
                        Self::collect_addr_taken_and_structs(eb, out);
                    }
                }
                StmtKind::While { cond, body } => {
                    Self::scan_addr_expr(cond, out);
                    Self::collect_addr_taken_and_structs(body, out);
                }
                StmtKind::For {
                    init,
                    cond,
                    step,
                    body,
                } => {
                    if let Some(i) = init {
                        Self::collect_addr_taken_and_structs(&[*i.clone()], out);
                    }
                    if let Some(c) = cond {
                        Self::scan_addr_expr(c, out);
                    }
                    if let Some(st) = step {
                        Self::scan_addr_expr(st, out);
                    }
                    Self::collect_addr_taken_and_structs(body, out);
                }
                StmtKind::Foreach { iterable, body, .. } => {
                    Self::scan_addr_expr(iterable, out);
                    Self::collect_addr_taken_and_structs(body, out);
                }
                StmtKind::Switch {
                    expr,
                    cases,
                    default,
                } => {
                    Self::scan_addr_expr(expr, out);
                    for c in cases {
                        Self::scan_addr_expr(&c.value, out);
                        Self::collect_addr_taken_and_structs(&c.body, out);
                    }
                    if let Some(def) = default {
                        Self::collect_addr_taken_and_structs(def, out);
                    }
                }
                StmtKind::Return(Some(e)) => Self::scan_addr_expr(e, out),
                _ => {}
            }
        }
    }

    fn scan_addr_expr(expr: &Expr, out: &mut HashSet<String>) {
        match &expr.kind {
            ExprKind::Unary {
                op: UnaryOp::AddrOf,
                expr: inner,
            } => {
                if let ExprKind::Ident(n) = &inner.kind {
                    out.insert(n.clone());
                }
                Self::scan_addr_expr(inner, out);
            }
            ExprKind::Binary { left, right, .. } => {
                Self::scan_addr_expr(left, out);
                Self::scan_addr_expr(right, out);
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Cast { expr: e, .. }
            | ExprKind::PreIncDec { target: e, .. }
            | ExprKind::PostIncDec { target: e, .. } => Self::scan_addr_expr(e, out),
            ExprKind::Assign { target, value, .. } => {
                Self::scan_addr_expr(target, out);
                Self::scan_addr_expr(value, out);
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                Self::scan_addr_expr(cond, out);
                Self::scan_addr_expr(then_expr, out);
                Self::scan_addr_expr(else_expr, out);
            }
            ExprKind::Call { callee, args } => {
                Self::scan_addr_expr(callee, out);
                for a in args {
                    Self::scan_addr_expr(a, out);
                }
            }
            ExprKind::Field { target, .. } => Self::scan_addr_expr(target, out),
            ExprKind::Index { target, index } => {
                Self::scan_addr_expr(target, out);
                Self::scan_addr_expr(index, out);
            }
            ExprKind::ArrayLit(elems) => {
                for e in elems {
                    Self::scan_addr_expr(e, out);
                }
            }
            ExprKind::NewArray { len, .. } => Self::scan_addr_expr(len, out),
            ExprKind::NewStruct { fields, args, .. } => {
                for (_, e) in fields {
                    Self::scan_addr_expr(e, out);
                }
                for a in args {
                    Self::scan_addr_expr(a, out);
                }
            }
            ExprKind::InterpString(items) => {
                for it in items {
                    if let InterpItem::Expr(e) = it {
                        Self::scan_addr_expr(e, out);
                    }
                }
            }
            _ => {}
        }
    }

    fn alloc_stack_slot(&mut self, b: &mut BodyBuf, size: usize) -> u32 {
        let aligned = ((size.max(4) + 7) & !7) as i32;
        if b.saved_sp_local.is_none() {
            let sp_save = b.alloc_local(VAL_I32);
            b.op_u32(0x23, 1); // global.get sp
            b.op_u32(0x21, sp_save);
            b.saved_sp_local = Some(sp_save);
            b.uses_sp = true;
        }
        let slot = b.alloc_local(VAL_I32);
        b.op_u32(0x23, 1);
        b.op_u32(0x21, slot);
        b.op_u32(0x23, 1);
        b.i32_const(aligned);
        b.op(0x6A);
        b.op_u32(0x24, 1);
        slot
    }

    fn compile_func(&mut self, f: &FuncDecl, owner: Option<&str>) -> Vec<u8> {
        let mut param_types = Vec::new();
        if owner.is_some() {
            param_types.push(VAL_I32);
        }
        for p in &f.params {
            let pt = self.resolve_te(&p.ty);
            param_types.push(self.wasm_val_type(&pt));
        }
        let mut b = BodyBuf::new(&param_types);
        b.current_struct = owner.map(|s| s.to_string());

        let mut addr_taken = HashSet::new();
        Self::collect_addr_taken_and_structs(&f.body, &mut addr_taken);

        let mut p_idx = 0u32;
        if owner.is_some() {
            b.self_local = Some(0);
            p_idx = 1;
        }
        for p in &f.params {
            let pty = self.resolve_te(&p.ty);
            if addr_taken.contains(&p.name) {
                let sz = self.type_size(&pty);
                let slot = self.alloc_stack_slot(&mut b, sz);
                b.op_u32(0x20, slot);
                b.op_u32(0x20, p_idx);
                self.emit_store_at(&mut b, &pty);
                b.vars[0].insert(
                    p.name.clone(),
                    LocalVar {
                        idx: slot,
                        ty: pty,
                        in_mem: true,
                    },
                );
            } else {
                b.vars[0].insert(
                    p.name.clone(),
                    LocalVar {
                        idx: p_idx,
                        ty: pty,
                        in_mem: false,
                    },
                );
            }
            p_idx += 1;
        }

        // Reserve saved_sp upfront if any address-taken / struct exists inside
        if !addr_taken.is_empty() {
            let sp_save = b.alloc_local(VAL_I32);
            b.op_u32(0x23, 1);
            b.op_u32(0x21, sp_save);
            b.saved_sp_local = Some(sp_save);
            b.uses_sp = true;
        }

        let ret_ty = self.resolve_te(&f.ret_ty);
        for st in &f.body {
            self.emit_stmt(&mut b, st, &addr_taken, &ret_ty);
        }

        if let Some(sp_save) = b.saved_sp_local {
            b.op_u32(0x20, sp_save);
            b.op_u32(0x24, 1);
        }

        // Ensure valid fallthrough return value if non-void function ends cleanly
        if ret_ty != Type::Void {
            self.emit_default_val(&mut b, &ret_ty);
        }
        b.encode()
    }

    fn emit_ui_dispatchers(&mut self) {
        // pkp_ui_dispatch(cb_id: i32)
        {
            let mut b = BodyBuf::new(&[VAL_I32]);
            for (i, fname) in self.checked.ui_callbacks.iter().enumerate() {
                if let Some(sig) = self.checked.funcs.get(fname) {
                    if sig.params.is_empty() && sig.ret_ty == Type::Void {
                        let target = self.func_idx[&sig.c_name];
                        b.op_u32(0x20, 0);
                        b.i32_const((i + 1) as i32);
                        b.op(0x46); // eq
                        b.op(0x04); b.op(BLOCK_VOID);
                        b.op_u32(0x10, target);
                        b.op(0x0F); // return
                        b.op(0x0B);
                    }
                }
            }
            self.set_body(self.fn_ui_dispatch, b.encode());
        }

        // pkp_ui_dispatch_str(cb_id: i32, ptr: i32)
        {
            let mut b = BodyBuf::new(&[VAL_I32, VAL_I32]);
            for (i, fname) in self.checked.ui_callbacks.iter().enumerate() {
                if let Some(sig) = self.checked.funcs.get(fname) {
                    if sig.params.len() == 1 && sig.params[0].1 == Type::String && sig.ret_ty == Type::Void {
                        let target = self.func_idx[&sig.c_name];
                        b.op_u32(0x20, 0);
                        b.i32_const((i + 1) as i32);
                        b.op(0x46);
                        b.op(0x04); b.op(BLOCK_VOID);
                        b.op_u32(0x20, 1);
                        b.op_u32(0x10, target);
                        b.op(0x0F);
                        b.op(0x0B);
                    }
                }
            }
            self.set_body(self.fn_ui_dispatch_str, b.encode());
        }
    }

    fn emit_main(&mut self, items: &[Item]) {
        let mut b = BodyBuf::new(&[]);
        let mut addr_taken = HashSet::new();
        for item in items {
            if let Item::Stmt(s) = item {
                Self::collect_addr_taken_and_structs(&[s.clone()], &mut addr_taken);
            } else if let Item::Global(g) = item {
                if let Some(e) = &g.init {
                    Self::scan_addr_expr(e, &mut addr_taken);
                }
            }
        }
        if !addr_taken.is_empty() {
            let sp_save = b.alloc_local(VAL_I32);
            b.op_u32(0x23, 1);
            b.op_u32(0x21, sp_save);
            b.saved_sp_local = Some(sp_save);
        }

        for item in items {
            match item {
                Item::Global(g) => {
                    if let Some(init) = &g.init {
                        let gty = self.global_var_types[&g.name].clone();
                        if let Some(&addr) = self.global_mem_addr.get(&g.name) {
                            if matches!(gty, Type::Struct(_)) {
                                let sz = self.type_size(&gty) as i32;
                                let tmp = b.alloc_local(VAL_I32);
                                self.emit_expr(&mut b, init, Some(&gty));
                                b.op_u32(0x21, tmp);
                                b.i32_const(addr as i32);
                                b.op_u32(0x20, tmp);
                                b.i32_const(sz);
                                b.op_u32(0x10, self.fn_memcpy);
                            } else {
                                b.i32_const(addr as i32);
                                self.emit_expr(&mut b, init, Some(&gty));
                                self.emit_coerce(&mut b, &init.resolved_ty, &gty);
                                self.emit_store_at(&mut b, &gty);
                            }
                        } else {
                            let gidx = self.global_idx[&g.name];
                            self.emit_expr(&mut b, init, Some(&gty));
                            self.emit_coerce(&mut b, &init.resolved_ty, &gty);
                            b.op_u32(0x24, gidx);
                        }
                    }
                }
                Item::Stmt(s) => self.emit_stmt(&mut b, s, &addr_taken, &Type::Void),
                _ => {}
            }
        }

        if let Some(msym) = &self.checked.main_func {
            if let Some(&fidx) = self.func_idx.get(msym) {
                b.op_u32(0x10, fidx);
            }
        }

        if let Some(sp_save) = b.saved_sp_local {
            b.op_u32(0x20, sp_save);
            b.op_u32(0x24, 1);
        }
        self.set_body(self.fn_main, b.encode());
    }

    fn emit_default_val(&self, b: &mut BodyBuf, ty: &Type) {
        match ty {
            Type::Long => b.i64_const(0),
            Type::Float => b.f32_const(0.0),
            Type::Double => b.f64_const(0.0),
            _ => b.i32_const(0),
        }
    }

    fn emit_load_at(&self, b: &mut BodyBuf, ty: &Type) {
        match ty {
            Type::Bool | Type::Byte | Type::Char => b.mem_op(0x2D, 0, 0), // i32.load8_u
            Type::Long => b.mem_op(0x29, 3, 0),
            Type::Float => b.mem_op(0x2A, 2, 0),
            Type::Double => b.mem_op(0x2B, 3, 0),
            _ => b.mem_op(0x28, 2, 0), // i32.load
        }
    }

    fn emit_store_at(&self, b: &mut BodyBuf, ty: &Type) {
        match ty {
            Type::Bool | Type::Byte | Type::Char => b.mem_op(0x3A, 0, 0), // i32.store8
            Type::Long => b.mem_op(0x37, 3, 0),
            Type::Float => b.mem_op(0x38, 2, 0),
            Type::Double => b.mem_op(0x39, 3, 0),
            _ => b.mem_op(0x36, 2, 0), // i32.store
        }
    }

    fn emit_coerce(&mut self, b: &mut BodyBuf, from: &Type, to: &Type) {
        if from == to || *from == Type::Unknown || *to == Type::Unknown {
            return;
        }
        match (from, to) {
            (Type::Int | Type::Byte | Type::Char | Type::Bool | Type::Enum(_), Type::Long) => {
                b.op(0xAC); // i64.extend_i32_s
            }
            (Type::Long, Type::Int | Type::Byte | Type::Char | Type::Bool | Type::Enum(_)) => {
                b.op(0xA7); // i32.wrap_i64
            }
            (Type::Int | Type::Byte | Type::Char | Type::Enum(_), Type::Double) => {
                b.op(0xB7); // f64.convert_i32_s
            }
            (Type::Int | Type::Byte | Type::Char | Type::Enum(_), Type::Float) => {
                b.op(0xB2); // f32.convert_i32_s
            }
            (Type::Long, Type::Double) => b.op(0xB9), // f64.convert_i64_s
            (Type::Long, Type::Float) => b.op(0xB4),  // f32.convert_i64_s
            (Type::Float, Type::Double) => b.op(0xBB), // f64.promote_f32
            (Type::Double, Type::Float) => b.op(0xB6), // f32.demote_f64
            (Type::Double, Type::Int | Type::Byte | Type::Char) => b.op(0xAA), // i32.trunc_f64_s
            (Type::Float, Type::Int | Type::Byte | Type::Char) => b.op(0xA8),  // i32.trunc_f32_s
            (Type::Double, Type::Long) => b.op(0xB0), // i64.trunc_f64_s
            (Type::Float, Type::Long) => b.op(0xAE),  // i64.trunc_f32_s
            _ => {}
        }
    }

    fn emit_to_string(&mut self, b: &mut BodyBuf, ty: &Type) {
        match ty {
            Type::String => {}
            Type::Int | Type::Byte | Type::Enum(_) | Type::FuncRef(_) => {
                let f = self.import_map["str_from_i32"];
                b.op_u32(0x10, f);
            }
            Type::Long => {
                let f = self.import_map["str_from_i64"];
                b.op_u32(0x10, f);
            }
            Type::Float => {
                b.op(0xBB); // promote to f64
                let f = self.import_map["str_from_f64"];
                b.op_u32(0x10, f);
            }
            Type::Double => {
                let f = self.import_map["str_from_f64"];
                b.op_u32(0x10, f);
            }
            Type::Bool => {
                let f = self.import_map["str_from_bool"];
                b.op_u32(0x10, f);
            }
            Type::Char => {
                let f = self.import_map["str_from_char"];
                b.op_u32(0x10, f);
            }
            Type::Ptr(_) => {
                let f = self.import_map["str_from_i32"];
                b.op_u32(0x10, f);
            }
            _ => {
                let f = self.import_map["str_from_i32"];
                b.op_u32(0x10, f);
            }
        }
    }

    fn emit_stmt(
        &mut self,
        b: &mut BodyBuf,
        stmt: &Stmt,
        addr_taken: &HashSet<String>,
        ret_ty: &Type,
    ) {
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
                if matches!(ty, Type::Struct(_)) {
                    let sz = self.type_size(&ty);
                    let slot = self.alloc_stack_slot(b, sz);
                    if let Some(init) = &v.init {
                        self.emit_expr(b, init, Some(&ty));
                        // init pushed a ptr to struct bytes -> memcpy into slot
                        let src_tmp = b.alloc_local(VAL_I32);
                        b.op_u32(0x21, src_tmp);
                        b.op_u32(0x20, slot);
                        b.op_u32(0x20, src_tmp);
                        b.i32_const(sz as i32);
                        b.op_u32(0x10, self.fn_memcpy);
                    }
                    b.vars.last_mut().unwrap().insert(
                        v.name.clone(),
                        LocalVar {
                            idx: slot,
                            ty,
                            in_mem: true,
                        },
                    );
                } else if addr_taken.contains(&v.name) {
                    let sz = self.type_size(&ty);
                    let slot = self.alloc_stack_slot(b, sz);
                    if let Some(init) = &v.init {
                        b.op_u32(0x20, slot);
                        self.emit_expr(b, init, Some(&ty));
                        self.emit_coerce(b, &init.resolved_ty, &ty);
                        self.emit_store_at(b, &ty);
                    }
                    b.vars.last_mut().unwrap().insert(
                        v.name.clone(),
                        LocalVar {
                            idx: slot,
                            ty,
                            in_mem: true,
                        },
                    );
                } else {
                    let vty = self.wasm_val_type(&ty);
                    let idx = b.alloc_local(vty);
                    if let Some(init) = &v.init {
                        self.emit_expr(b, init, Some(&ty));
                        self.emit_coerce(b, &init.resolved_ty, &ty);
                        b.op_u32(0x21, idx);
                    }
                    b.vars.last_mut().unwrap().insert(
                        v.name.clone(),
                        LocalVar {
                            idx,
                            ty,
                            in_mem: false,
                        },
                    );
                }
            }
            StmtKind::Expr(e) => {
                self.emit_expr(b, e, None);
                if e.resolved_ty != Type::Void && e.resolved_ty != Type::Unknown {
                    // Only drop if expression actually pushed a value
                    if !matches!(
                        e.kind,
                        ExprKind::Assign { .. }
                            | ExprKind::PreIncDec { .. }
                            | ExprKind::PostIncDec { .. }
                    ) {
                        b.op(0x1A); // drop
                    } else {
                        b.op(0x1A); // assign/incdec also push value
                    }
                }
            }
            StmtKind::Block(body) | StmtKind::Unsafe(body) => {
                b.vars.push(HashMap::new());
                for s in body {
                    self.emit_stmt(b, s, addr_taken, ret_ty);
                }
                b.vars.pop();
            }
            StmtKind::If {
                cond,
                then_body,
                else_body,
            } => {
                self.emit_expr(b, cond, Some(&Type::Bool));
                b.op(0x04);
                b.op(BLOCK_VOID);
                b.block_depth += 1;
                b.vars.push(HashMap::new());
                for s in then_body {
                    self.emit_stmt(b, s, addr_taken, ret_ty);
                }
                b.vars.pop();
                if let Some(eb) = else_body {
                    b.op(0x05);
                    b.vars.push(HashMap::new());
                    for s in eb {
                        self.emit_stmt(b, s, addr_taken, ret_ty);
                    }
                    b.vars.pop();
                }
                b.block_depth -= 1;
                b.op(0x0B);
            }
            StmtKind::While { cond, body } => {
                let break_d = b.block_depth + 1;
                let cont_d = b.block_depth + 2;
                b.op(0x02); b.op(BLOCK_VOID); // block $break
                b.op(0x03); b.op(BLOCK_VOID); // loop $cont
                b.block_depth += 2;
                b.loops.push(LoopFrame {
                    break_depth: break_d,
                    cont_depth: cont_d,
                });
                self.emit_expr(b, cond, Some(&Type::Bool));
                b.op(0x45); // i32.eqz
                b.op_u32(0x0D, b.block_depth - break_d);
                b.vars.push(HashMap::new());
                for s in body {
                    self.emit_stmt(b, s, addr_taken, ret_ty);
                }
                b.vars.pop();
                b.op_u32(0x0C, b.block_depth - cont_d);
                b.loops.pop();
                b.block_depth -= 2;
                b.op(0x0B); // end loop
                b.op(0x0B); // end block
            }
            StmtKind::For {
                init,
                cond,
                step,
                body,
            } => {
                b.vars.push(HashMap::new());
                if let Some(i) = init {
                    self.emit_stmt(b, i, addr_taken, ret_ty);
                }
                let break_d = b.block_depth + 1;
                let outer_d = b.block_depth + 2;
                let cont_d = b.block_depth + 3;
                b.op(0x02); b.op(BLOCK_VOID); // block $break
                b.op(0x03); b.op(BLOCK_VOID); // loop $outer
                b.block_depth += 2;
                if let Some(c) = cond {
                    self.emit_expr(b, c, Some(&Type::Bool));
                    b.op(0x45);
                    b.op_u32(0x0D, b.block_depth - break_d);
                }
                b.op(0x02); b.op(BLOCK_VOID); // block $cont
                b.block_depth += 1;
                b.loops.push(LoopFrame {
                    break_depth: break_d,
                    cont_depth: cont_d,
                });
                for s in body {
                    self.emit_stmt(b, s, addr_taken, ret_ty);
                }
                b.loops.pop();
                b.block_depth -= 1;
                b.op(0x0B); // end $cont
                if let Some(st) = step {
                    self.emit_expr(b, st, None);
                    if st.resolved_ty != Type::Void {
                        b.op(0x1A);
                    }
                }
                b.op_u32(0x0C, b.block_depth - outer_d);
                b.block_depth -= 2;
                b.op(0x0B); // end loop
                b.op(0x0B); // end block
                b.vars.pop();
            }
            StmtKind::Foreach {
                item_name,
                item_ty,
                iterable,
                body,
            } => {
                let iter_local = b.alloc_local(VAL_I32);
                let idx_local = b.alloc_local(VAL_I32);
                let len_local = b.alloc_local(VAL_I32);
                self.emit_expr(b, iterable, None);
                b.op_u32(0x21, iter_local);
                b.i32_const(0);
                b.op_u32(0x21, idx_local);
                if iterable.resolved_ty == Type::String {
                    b.op_u32(0x20, iter_local);
                    let slen = self.import_map["str_len"];
                    b.op_u32(0x10, slen);
                    b.op_u32(0x21, len_local);
                } else {
                    b.op_u32(0x20, iter_local);
                    b.mem_op(0x28, 2, 4); // hdr.len
                    b.op_u32(0x21, len_local);
                }
                let elem = self.resolve_te(item_ty);
                let elem_vty = self.wasm_val_type(&elem);
                let elem_local = b.alloc_local(elem_vty);
                let break_d = b.block_depth + 1;
                let outer_d = b.block_depth + 2;
                let cont_d = b.block_depth + 3;
                b.op(0x02); b.op(BLOCK_VOID);
                b.op(0x03); b.op(BLOCK_VOID);
                b.block_depth += 2;
                b.op_u32(0x20, idx_local);
                b.op_u32(0x20, len_local);
                b.op(0x4E); // i32.ge_s
                b.op_u32(0x0D, b.block_depth - break_d);
                if iterable.resolved_ty == Type::String {
                    b.op_u32(0x20, iter_local);
                    b.op_u32(0x20, idx_local);
                    b.op(0x6A);
                    b.mem_op(0x2D, 0, 0);
                    b.op_u32(0x21, elem_local);
                } else {
                    let esz = self.type_size(&elem) as i32;
                    b.op_u32(0x20, iter_local);
                    b.mem_op(0x28, 2, 0); // data ptr
                    b.op_u32(0x20, idx_local);
                    b.i32_const(esz);
                    b.op(0x6C);
                    b.op(0x6A);
                    if !matches!(elem, Type::Struct(_)) {
                        self.emit_load_at(b, &elem);
                    }
                    b.op_u32(0x21, elem_local);
                }
                b.op(0x02); b.op(BLOCK_VOID);
                b.block_depth += 1;
                b.loops.push(LoopFrame {
                    break_depth: break_d,
                    cont_depth: cont_d,
                });
                b.vars.push(HashMap::new());
                b.vars.last_mut().unwrap().insert(
                    item_name.clone(),
                    LocalVar {
                        idx: elem_local,
                        ty: elem.clone(),
                        in_mem: matches!(elem, Type::Struct(_)),
                    },
                );
                for s in body {
                    self.emit_stmt(b, s, addr_taken, ret_ty);
                }
                b.vars.pop();
                b.loops.pop();
                b.block_depth -= 1;
                b.op(0x0B); // end cont
                b.op_u32(0x20, idx_local);
                b.i32_const(1);
                b.op(0x6A);
                b.op_u32(0x21, idx_local);
                b.op_u32(0x0C, b.block_depth - outer_d);
                b.block_depth -= 2;
                b.op(0x0B);
                b.op(0x0B);
            }
            StmtKind::Switch {
                expr,
                cases,
                default,
            } => {
                let ety = expr.resolved_ty.clone();
                let evty = self.wasm_val_type(&ety);
                let val_local = b.alloc_local(evty);
                self.emit_expr(b, expr, None);
                b.op_u32(0x21, val_local);
                let mut opened = 0u32;
                for c in cases {
                    b.op_u32(0x20, val_local);
                    self.emit_expr(b, &c.value, Some(&ety));
                    if ety == Type::String {
                        let seq = self.import_map["str_eq"];
                        b.op_u32(0x10, seq);
                    } else if ety == Type::Long {
                        b.op(0x51);
                    } else {
                        b.op(0x46);
                    }
                    b.op(0x04); b.op(BLOCK_VOID);
                    b.block_depth += 1;
                    b.vars.push(HashMap::new());
                    for s in &c.body {
                        if !matches!(s.kind, StmtKind::Break) {
                            self.emit_stmt(b, s, addr_taken, ret_ty);
                        }
                    }
                    b.vars.pop();
                    b.op(0x05); // else
                    opened += 1;
                }
                if let Some(def) = default {
                    b.vars.push(HashMap::new());
                    for s in def {
                        if !matches!(s.kind, StmtKind::Break) {
                            self.emit_stmt(b, s, addr_taken, ret_ty);
                        }
                    }
                    b.vars.pop();
                }
                for _ in 0..opened {
                    b.block_depth -= 1;
                    b.op(0x0B);
                }
            }
            StmtKind::Return(val) => {
                if let Some(e) = val {
                    self.emit_expr(b, e, Some(ret_ty));
                    self.emit_coerce(b, &e.resolved_ty, ret_ty);
                }
                if let Some(sp_save) = b.saved_sp_local {
                    b.op_u32(0x20, sp_save);
                    b.op_u32(0x24, 1);
                }
                b.op(0x0F);
            }
            StmtKind::Break => {
                if let Some(frame) = b.loops.last() {
                    let rel = b.block_depth - frame.break_depth;
                    b.op_u32(0x0C, rel);
                }
            }
            StmtKind::Continue => {
                if let Some(frame) = b.loops.last() {
                    let rel = b.block_depth - frame.cont_depth;
                    b.op_u32(0x0C, rel);
                }
            }
        }
    }

    fn emit_addr(&mut self, b: &mut BodyBuf, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if let Some(lv) = b.lookup(name) {
                    if lv.in_mem {
                        b.op_u32(0x20, lv.idx);
                        return true;
                    }
                    return false;
                }
                if let Some(&addr) = self.global_mem_addr.get(name) {
                    b.i32_const(addr as i32);
                    return true;
                }
                false
            }
            ExprKind::This => {
                if let Some(sl) = b.self_local {
                    b.op_u32(0x20, sl);
                    return true;
                }
                false
            }
            ExprKind::Field { target, name } => {
                let (sname, base_is_ptr) = match &target.resolved_ty {
                    Type::Struct(sn) => (sn.clone(), false),
                    Type::Ptr(inner) => match inner.as_ref() {
                        Type::Struct(sn) => (sn.clone(), true),
                        _ => return false,
                    },
                    _ => return false,
                };
                let sinfo = self.checked.structs[&sname].clone();
                let Some(&fidx) = sinfo.field_map.get(name) else {
                    return false;
                };
                let offset = sinfo.fields[fidx].offset as i32;
                if base_is_ptr {
                    self.emit_expr(b, target, None);
                } else if !self.emit_addr(b, target) {
                    return false;
                }
                if offset != 0 {
                    b.i32_const(offset);
                    b.op(0x6A);
                }
                true
            }
            ExprKind::Index { target, index } => {
                match &target.resolved_ty {
                    Type::Array(elem) => {
                        let esz = self.type_size(elem) as i32;
                        self.emit_expr(b, target, None);
                        b.mem_op(0x28, 2, 0); // hdr.data
                        self.emit_expr(b, index, Some(&Type::Int));
                        b.i32_const(esz);
                        b.op(0x6C);
                        b.op(0x6A);
                        true
                    }
                    Type::Ptr(elem) => {
                        let esz = self.type_size(elem) as i32;
                        self.emit_expr(b, target, None);
                        self.emit_expr(b, index, Some(&Type::Int));
                        b.i32_const(esz);
                        b.op(0x6C);
                        b.op(0x6A);
                        true
                    }
                    _ => false,
                }
            }
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr: inner,
            } => {
                self.emit_expr(b, inner, None);
                true
            }
            _ => false,
        }
    }

    fn emit_expr(&mut self, b: &mut BodyBuf, expr: &Expr, _hint: Option<&Type>) {
        match &expr.kind {
            ExprKind::IntLit(v, is_long) => {
                if *is_long {
                    b.i64_const(*v);
                } else {
                    b.i32_const(*v as i32);
                }
            }
            ExprKind::DoubleLit(v) => b.f64_const(*v),
            ExprKind::FloatLit(v) => b.f32_const(*v),
            ExprKind::BoolLit(v) => b.i32_const(if *v { 1 } else { 0 }),
            ExprKind::CharLit(c) => b.i32_const(*c as i32),
            ExprKind::NullLit => b.i32_const(0),
            ExprKind::StringLit(s) => {
                let addr = self.intern_string(s);
                b.i32_const(addr as i32);
            }
            ExprKind::InterpString(items) => {
                if items.is_empty() {
                    let addr = self.intern_string("");
                    b.i32_const(addr as i32);
                    return;
                }
                let mut first = true;
                for it in items {
                    match it {
                        InterpItem::Text(t) => {
                            let addr = self.intern_string(t);
                            b.i32_const(addr as i32);
                        }
                        InterpItem::Expr(e) => {
                            self.emit_expr(b, e, None);
                            self.emit_to_string(b, &e.resolved_ty);
                        }
                    }
                    if first {
                        first = false;
                    } else {
                        let cat = self.import_map["str_concat"];
                        b.op_u32(0x10, cat);
                    }
                }
            }
            ExprKind::This => {
                if let Some(sl) = b.self_local {
                    b.op_u32(0x20, sl);
                } else {
                    b.i32_const(0);
                }
            }
            ExprKind::Ident(name) => {
                if let Type::FuncRef(fname) = &expr.resolved_ty {
                    let id = self.checked.ui_callback_ids.get(fname).copied().unwrap_or(0);
                    b.i32_const(id as i32);
                    return;
                }
                if let Some(lv) = b.lookup(name) {
                    if lv.in_mem && !matches!(lv.ty, Type::Struct(_)) {
                        b.op_u32(0x20, lv.idx);
                        self.emit_load_at(b, &lv.ty);
                    } else {
                        b.op_u32(0x20, lv.idx);
                    }
                } else if let Some(&gidx) = self.global_idx.get(name) {
                    b.op_u32(0x23, gidx);
                } else if let Some(&addr) = self.global_mem_addr.get(name) {
                    let gty = self.global_var_types[name].clone();
                    b.i32_const(addr as i32);
                    if !matches!(gty, Type::Struct(_)) {
                        self.emit_load_at(b, &gty);
                    }
                } else {
                    b.i32_const(0);
                }
            }
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Neg => {
                    match inner.resolved_ty {
                        Type::Double => {
                            self.emit_expr(b, inner, None);
                            b.op(0x9A); // f64.neg
                        }
                        Type::Float => {
                            self.emit_expr(b, inner, None);
                            b.op(0x8C); // f32.neg
                        }
                        Type::Long => {
                            b.i64_const(0);
                            self.emit_expr(b, inner, None);
                            b.op(0x7D); // i64.sub
                        }
                        _ => {
                            b.i32_const(0);
                            self.emit_expr(b, inner, None);
                            b.op(0x6B); // i32.sub
                        }
                    }
                }
                UnaryOp::Not => {
                    self.emit_expr(b, inner, None);
                    b.op(0x45); // i32.eqz
                }
                UnaryOp::BitNot => {
                    self.emit_expr(b, inner, None);
                    if inner.resolved_ty == Type::Long {
                        b.i64_const(-1);
                        b.op(0x85); // i64.xor
                    } else {
                        b.i32_const(-1);
                        b.op(0x73); // i32.xor
                    }
                }
                UnaryOp::AddrOf => {
                    if !self.emit_addr(b, inner) {
                        b.i32_const(0);
                    }
                }
                UnaryOp::Deref => {
                    self.emit_expr(b, inner, None);
                    if !matches!(expr.resolved_ty, Type::Struct(_)) {
                        self.emit_load_at(b, &expr.resolved_ty);
                    }
                }
            },
            ExprKind::PreIncDec { is_inc, target } => {
                let delta = if *is_inc { 1 } else { -1 };
                self.emit_inc_dec(b, target, delta, false);
            }
            ExprKind::PostIncDec { is_inc, target } => {
                let delta = if *is_inc { 1 } else { -1 };
                self.emit_inc_dec(b, target, delta, true);
            }
            ExprKind::Assign { target, op, value } => {
                self.emit_assign(b, target, *op, value);
            }
            ExprKind::Binary { op, left, right } => {
                self.emit_binary(b, *op, left, right);
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let rty = self.wasm_val_type(&expr.resolved_ty);
                self.emit_expr(b, cond, Some(&Type::Bool));
                b.op(0x04); b.op(rty);
                self.emit_expr(b, then_expr, Some(&expr.resolved_ty));
                self.emit_coerce(b, &then_expr.resolved_ty, &expr.resolved_ty);
                b.op(0x05);
                self.emit_expr(b, else_expr, Some(&expr.resolved_ty));
                self.emit_coerce(b, &else_expr.resolved_ty, &expr.resolved_ty);
                b.op(0x0B);
            }
            ExprKind::Cast { ty, expr: inner } => {
                let to = self.resolve_te(ty);
                self.emit_expr(b, inner, None);
                self.emit_coerce(b, &inner.resolved_ty, &to);
            }
            ExprKind::SizeOf(ty) => {
                let t = self.resolve_te(ty);
                b.i32_const(self.type_size(&t) as i32);
            }
            ExprKind::ArrayLit(elems) => {
                let elem_ty = match &expr.resolved_ty {
                    Type::Array(inner) => inner.as_ref().clone(),
                    _ => Type::Int,
                };
                let esz = self.type_size(&elem_ty) as i32;
                let hdr = b.alloc_local(VAL_I32);
                b.i32_const(elems.len() as i32);
                b.i32_const(esz);
                b.op_u32(0x10, self.fn_arr_new);
                b.op_u32(0x21, hdr);
                for (i, el) in elems.iter().enumerate() {
                    b.op_u32(0x20, hdr);
                    b.mem_op(0x28, 2, 0); // data ptr
                    if i > 0 {
                        b.i32_const((i as i32) * esz);
                        b.op(0x6A);
                    }
                    self.emit_expr(b, el, Some(&elem_ty));
                    self.emit_coerce(b, &el.resolved_ty, &elem_ty);
                    self.emit_store_at(b, &elem_ty);
                }
                b.op_u32(0x20, hdr);
            }
            ExprKind::NewArray { elem_ty, len } => {
                let et = self.resolve_te(elem_ty);
                let esz = self.type_size(&et) as i32;
                self.emit_expr(b, len, Some(&Type::Int));
                b.i32_const(esz);
                b.op_u32(0x10, self.fn_arr_new);
            }
            ExprKind::NewStruct { name, fields, args } => {
                let sinfo = self.checked.structs[name].clone();
                let slot = self.alloc_stack_slot(b, sinfo.byte_size);
                // Zero-initialize
                if !args.is_empty() {
                    for (fi, a) in sinfo.fields.iter().zip(args.iter()) {
                        b.op_u32(0x20, slot);
                        if fi.offset > 0 {
                            b.i32_const(fi.offset as i32);
                            b.op(0x6A);
                        }
                        self.emit_expr(b, a, Some(&fi.ty));
                        self.emit_coerce(b, &a.resolved_ty, &fi.ty);
                        self.emit_store_at(b, &fi.ty);
                    }
                } else {
                    for (fname, fexpr) in fields {
                        let idx = sinfo.field_map[fname];
                        let fi = &sinfo.fields[idx];
                        b.op_u32(0x20, slot);
                        if fi.offset > 0 {
                            b.i32_const(fi.offset as i32);
                            b.op(0x6A);
                        }
                        self.emit_expr(b, fexpr, Some(&fi.ty));
                        self.emit_coerce(b, &fexpr.resolved_ty, &fi.ty);
                        self.emit_store_at(b, &fi.ty);
                    }
                }
                b.op_u32(0x20, slot);
            }
            ExprKind::Index { target, index } => {
                match &target.resolved_ty {
                    Type::String => {
                        self.emit_expr(b, target, None);
                        self.emit_expr(b, index, Some(&Type::Int));
                        b.op(0x6A);
                        b.mem_op(0x2D, 0, 0);
                    }
                    Type::Array(elem) | Type::Ptr(elem) => {
                        let esz = self.type_size(elem) as i32;
                        self.emit_expr(b, target, None);
                        if matches!(target.resolved_ty, Type::Array(_)) {
                            b.mem_op(0x28, 2, 0); // hdr.data
                        }
                        self.emit_expr(b, index, Some(&Type::Int));
                        b.i32_const(esz);
                        b.op(0x6C);
                        b.op(0x6A);
                        if !matches!(elem.as_ref(), Type::Struct(_)) {
                            self.emit_load_at(b, elem);
                        }
                    }
                    _ => b.i32_const(0),
                }
            }
            ExprKind::Field { target, name } => {
                if let ExprKind::Ident(base) = &target.kind {
                    if b.lookup(base).is_none() && !self.global_idx.contains_key(base) {
                        if let Some(variants) = self.checked.enums.get(base) {
                            let val = variants.get(name).copied().unwrap_or(0);
                            b.i32_const(val as i32);
                            return;
                        }
                    }
                }
                match &target.resolved_ty {
                    Type::Array(_) if name == "Length" => {
                        self.emit_expr(b, target, None);
                        b.mem_op(0x28, 2, 4);
                    }
                    Type::String if name == "Length" => {
                        self.emit_expr(b, target, None);
                        let slen = self.import_map["str_len"];
                        b.op_u32(0x10, slen);
                    }
                    Type::Struct(_) | Type::Ptr(_) => {
                        let sn = match &target.resolved_ty {
                            Type::Struct(s) => s.clone(),
                            Type::Ptr(i) => match i.as_ref() {
                                Type::Struct(s) => s.clone(),
                                _ => {
                                    b.i32_const(0);
                                    return;
                                }
                            },
                            _ => unreachable!(),
                        };
                        let sinfo = self.checked.structs[&sn].clone();
                        let fi = &sinfo.fields[sinfo.field_map[name]];
                        self.emit_expr(b, target, None);
                        if fi.offset > 0 {
                            b.i32_const(fi.offset as i32);
                            b.op(0x6A);
                        }
                        if !matches!(fi.ty, Type::Struct(_)) {
                            self.emit_load_at(b, &fi.ty);
                        }
                    }
                    _ => b.i32_const(0),
                }
            }
            ExprKind::Call { callee, args } => {
                self.emit_call(b, callee, args);
            }
        }
    }

    fn emit_inc_dec(&mut self, b: &mut BodyBuf, target: &Expr, delta: i32, is_post: bool) {
        let ty = target.resolved_ty.clone();
        let vty = self.wasm_val_type(&ty);
        let old_l = b.alloc_local(vty);
        let new_l = b.alloc_local(vty);
        let is_mem_var = matches!(&target.kind, ExprKind::Ident(n) if b.lookup(n).is_some_and(|v| v.in_mem))
            || !matches!(&target.kind, ExprKind::Ident(_));

        if let ExprKind::Ident(name) = &target.kind {
            if !is_mem_var {
                if let Some(lv) = b.lookup(name) {
                    b.op_u32(0x20, lv.idx);
                    b.op_u32(0x21, old_l);
                    b.op_u32(0x20, old_l);
                    self.emit_add_delta(b, &ty, delta);
                    b.op_u32(0x22, new_l);
                    b.op_u32(0x21, lv.idx);
                    b.op_u32(0x20, if is_post { old_l } else { new_l });
                    return;
                } else if let Some(&gidx) = self.global_idx.get(name) {
                    b.op_u32(0x23, gidx);
                    b.op_u32(0x21, old_l);
                    b.op_u32(0x20, old_l);
                    self.emit_add_delta(b, &ty, delta);
                    b.op_u32(0x22, new_l);
                    b.op_u32(0x24, gidx);
                    b.op_u32(0x20, if is_post { old_l } else { new_l });
                    return;
                }
            }
        }
        let addr_l = b.alloc_local(VAL_I32);
        if self.emit_addr(b, target) {
            b.op_u32(0x22, addr_l);
            self.emit_load_at(b, &ty);
            b.op_u32(0x21, old_l);
            b.op_u32(0x20, addr_l);
            b.op_u32(0x20, old_l);
            self.emit_add_delta(b, &ty, delta);
            b.op_u32(0x22, new_l);
            self.emit_store_at(b, &ty);
            b.op_u32(0x20, if is_post { old_l } else { new_l });
        } else {
            b.i32_const(0);
        }
    }

    fn emit_add_delta(&self, b: &mut BodyBuf, ty: &Type, delta: i32) {
        match ty {
            Type::Long => {
                b.i64_const(delta as i64);
                b.op(0x7C);
            }
            Type::Double => {
                b.f64_const(delta as f64);
                b.op(0xA0);
            }
            Type::Float => {
                b.f32_const(delta as f32);
                b.op(0x92);
            }
            _ => {
                b.i32_const(delta);
                b.op(0x6A);
            }
        }
    }

    fn emit_assign(&mut self, b: &mut BodyBuf, target: &Expr, op: AssignOp, value: &Expr) {
        let tty = target.resolved_ty.clone();
        let vty = self.wasm_val_type(&tty);
        let tmp = b.alloc_local(vty);

        if let ExprKind::Ident(name) = &target.kind {
            if let Some(lv) = b.lookup(name) {
                if !lv.in_mem {
                    if op == AssignOp::Assign {
                        self.emit_expr(b, value, Some(&tty));
                        self.emit_coerce(b, &value.resolved_ty, &tty);
                    } else {
                        b.op_u32(0x20, lv.idx);
                        self.emit_compound_rhs(b, &tty, op, value);
                    }
                    b.op_u32(0x22, tmp);
                    b.op_u32(0x21, lv.idx);
                    b.op_u32(0x20, tmp);
                    return;
                }
            } else if let Some(&gidx) = self.global_idx.get(name) {
                if op == AssignOp::Assign {
                    self.emit_expr(b, value, Some(&tty));
                    self.emit_coerce(b, &value.resolved_ty, &tty);
                } else {
                    b.op_u32(0x23, gidx);
                    self.emit_compound_rhs(b, &tty, op, value);
                }
                b.op_u32(0x22, tmp);
                b.op_u32(0x24, gidx);
                b.op_u32(0x20, tmp);
                return;
            }
        }

        // Memory lvalue (deref, struct field, array index, address-taken local)
        let addr_l = b.alloc_local(VAL_I32);
        if self.emit_addr(b, target) {
            b.op_u32(0x21, addr_l);
            if matches!(tty, Type::Struct(_)) && op == AssignOp::Assign {
                let sz = self.type_size(&tty) as i32;
                self.emit_expr(b, value, Some(&tty));
                b.op_u32(0x21, tmp);
                b.op_u32(0x20, addr_l);
                b.op_u32(0x20, tmp);
                b.i32_const(sz);
                b.op_u32(0x10, self.fn_memcpy);
                b.op_u32(0x20, addr_l);
                return;
            }
            if op == AssignOp::Assign {
                self.emit_expr(b, value, Some(&tty));
                self.emit_coerce(b, &value.resolved_ty, &tty);
            } else {
                b.op_u32(0x20, addr_l);
                self.emit_load_at(b, &tty);
                self.emit_compound_rhs(b, &tty, op, value);
            }
            b.op_u32(0x21, tmp);
            b.op_u32(0x20, addr_l);
            b.op_u32(0x20, tmp);
            self.emit_store_at(b, &tty);
            b.op_u32(0x20, tmp);
        } else {
            self.emit_expr(b, value, None);
        }
    }

    fn emit_compound_rhs(&mut self, b: &mut BodyBuf, tty: &Type, op: AssignOp, value: &Expr) {
        if op == AssignOp::AddAssign && *tty == Type::String {
            self.emit_expr(b, value, None);
            self.emit_to_string(b, &value.resolved_ty);
            let cat = self.import_map["str_concat"];
            b.op_u32(0x10, cat);
            return;
        }
        self.emit_expr(b, value, Some(tty));
        self.emit_coerce(b, &value.resolved_ty, tty);
        let bin = match op {
            AssignOp::AddAssign => BinOp::Add,
            AssignOp::SubAssign => BinOp::Sub,
            AssignOp::MulAssign => BinOp::Mul,
            AssignOp::DivAssign => BinOp::Div,
            AssignOp::ModAssign => BinOp::Mod,
            AssignOp::Assign => unreachable!(),
        };
        self.emit_binop_inst(b, bin, tty);
    }

    fn emit_binary(&mut self, b: &mut BodyBuf, op: BinOp, left: &Expr, right: &Expr) {
        if op == BinOp::Add && (left.resolved_ty == Type::String || right.resolved_ty == Type::String) {
            self.emit_expr(b, left, None);
            self.emit_to_string(b, &left.resolved_ty);
            self.emit_expr(b, right, None);
            self.emit_to_string(b, &right.resolved_ty);
            let cat = self.import_map["str_concat"];
            b.op_u32(0x10, cat);
            return;
        }
        if matches!(op, BinOp::Eq | BinOp::Ne)
            && left.resolved_ty == Type::String
            && right.resolved_ty == Type::String
        {
            self.emit_expr(b, left, None);
            self.emit_expr(b, right, None);
            let seq = self.import_map["str_eq"];
            b.op_u32(0x10, seq);
            if op == BinOp::Ne {
                b.op(0x45);
            }
            return;
        }
        // Short-circuit && and ||
        if op == BinOp::And {
            self.emit_expr(b, left, Some(&Type::Bool));
            b.op(0x04); b.op(VAL_I32);
            self.emit_expr(b, right, Some(&Type::Bool));
            b.op(0x05);
            b.i32_const(0);
            b.op(0x0B);
            return;
        }
        if op == BinOp::Or {
            self.emit_expr(b, left, Some(&Type::Bool));
            b.op(0x04); b.op(VAL_I32);
            b.i32_const(1);
            b.op(0x05);
            self.emit_expr(b, right, Some(&Type::Bool));
            b.op(0x0B);
            return;
        }

        let common = if left.resolved_ty == Type::Double || right.resolved_ty == Type::Double {
            Type::Double
        } else if left.resolved_ty == Type::Float || right.resolved_ty == Type::Float {
            Type::Float
        } else if left.resolved_ty == Type::Long || right.resolved_ty == Type::Long {
            Type::Long
        } else {
            Type::Int
        };
        self.emit_expr(b, left, Some(&common));
        self.emit_coerce(b, &left.resolved_ty, &common);
        self.emit_expr(b, right, Some(&common));
        self.emit_coerce(b, &right.resolved_ty, &common);
        self.emit_binop_inst(b, op, &common);
    }

    fn emit_binop_inst(&self, b: &mut BodyBuf, op: BinOp, ty: &Type) {
        match ty {
            Type::Double => {
                b.op(match op {
                    BinOp::Add => 0xA0,
                    BinOp::Sub => 0xA1,
                    BinOp::Mul => 0xA2,
                    BinOp::Div => 0xA3,
                    BinOp::Eq => 0x61,
                    BinOp::Ne => 0x62,
                    BinOp::Lt => 0x63,
                    BinOp::Gt => 0x64,
                    BinOp::Le => 0x65,
                    BinOp::Ge => 0x66,
                    _ => 0xA0,
                });
            }
            Type::Float => {
                b.op(match op {
                    BinOp::Add => 0x92,
                    BinOp::Sub => 0x93,
                    BinOp::Mul => 0x94,
                    BinOp::Div => 0x95,
                    BinOp::Eq => 0x5B,
                    BinOp::Ne => 0x5C,
                    BinOp::Lt => 0x5D,
                    BinOp::Gt => 0x5E,
                    BinOp::Le => 0x5F,
                    BinOp::Ge => 0x60,
                    _ => 0x92,
                });
            }
            Type::Long => {
                b.op(match op {
                    BinOp::Add => 0x7C,
                    BinOp::Sub => 0x7D,
                    BinOp::Mul => 0x7E,
                    BinOp::Div => 0x7F,
                    BinOp::Mod => 0x81,
                    BinOp::BitAnd => 0x83,
                    BinOp::BitOr => 0x84,
                    BinOp::BitXor => 0x85,
                    BinOp::Shl => 0x86,
                    BinOp::Shr => 0x87,
                    BinOp::Eq => 0x51,
                    BinOp::Ne => 0x52,
                    BinOp::Lt => 0x53,
                    BinOp::Gt => 0x55,
                    BinOp::Le => 0x57,
                    BinOp::Ge => 0x59,
                    _ => 0x7C,
                });
            }
            _ => {
                b.op(match op {
                    BinOp::Add => 0x6A,
                    BinOp::Sub => 0x6B,
                    BinOp::Mul => 0x6C,
                    BinOp::Div => 0x6D,
                    BinOp::Mod => 0x6F,
                    BinOp::BitAnd => 0x71,
                    BinOp::BitOr => 0x72,
                    BinOp::BitXor => 0x73,
                    BinOp::Shl => 0x74,
                    BinOp::Shr => 0x75,
                    BinOp::Eq => 0x46,
                    BinOp::Ne => 0x47,
                    BinOp::Lt => 0x48,
                    BinOp::Gt => 0x4A,
                    BinOp::Le => 0x4C,
                    BinOp::Ge => 0x4E,
                    _ => 0x6A,
                });
            }
        }
    }

    fn emit_print(&mut self, b: &mut BodyBuf, arg: Option<&Expr>, nl: bool) {
        let Some(a) = arg else {
            let empty = self.intern_string("");
            b.i32_const(empty as i32);
            b.i32_const(if nl { 1 } else { 0 });
            let f = self.import_map["print_str"];
            b.op_u32(0x10, f);
            return;
        };
        self.emit_expr(b, a, None);
        match a.resolved_ty {
            Type::String => {
                b.i32_const(if nl { 1 } else { 0 });
                let f = self.import_map["print_str"];
                b.op_u32(0x10, f);
            }
            Type::Int | Type::Byte | Type::Enum(_) | Type::Ptr(_) => {
                b.i32_const(if nl { 1 } else { 0 });
                let f = self.import_map["print_i32"];
                b.op_u32(0x10, f);
            }
            Type::Long => {
                b.i32_const(if nl { 1 } else { 0 });
                let f = self.import_map["print_i64"];
                b.op_u32(0x10, f);
            }
            Type::Float => {
                b.op(0xBB);
                b.i32_const(if nl { 1 } else { 0 });
                let f = self.import_map["print_f64"];
                b.op_u32(0x10, f);
            }
            Type::Double => {
                b.i32_const(if nl { 1 } else { 0 });
                let f = self.import_map["print_f64"];
                b.op_u32(0x10, f);
            }
            Type::Bool => {
                b.i32_const(if nl { 1 } else { 0 });
                let f = self.import_map["print_bool"];
                b.op_u32(0x10, f);
            }
            Type::Char => {
                let sc = self.import_map["str_from_char"];
                b.op_u32(0x10, sc);
                b.i32_const(if nl { 1 } else { 0 });
                let f = self.import_map["print_str"];
                b.op_u32(0x10, f);
            }
            _ => {
                b.i32_const(if nl { 1 } else { 0 });
                let f = self.import_map["print_i32"];
                b.op_u32(0x10, f);
            }
        }
    }

    fn emit_call(&mut self, b: &mut BodyBuf, callee: &Expr, args: &[Expr]) {
        if let ExprKind::Field { target, name } = &callee.kind {
            if let ExprKind::Ident(ns) = &target.kind {
                if b.lookup(ns).is_none() && !self.global_idx.contains_key(ns) {
                    match ns.as_str() {
                        "Console" => {
                            let nl = name == "WriteLine";
                            self.emit_print(b, args.first(), nl);
                            return;
                        }
                        "Math" => {
                            match name.as_str() {
                                "Sqrt" => {
                                    self.emit_expr(b, &args[0], Some(&Type::Double));
                                    self.emit_coerce(b, &args[0].resolved_ty, &Type::Double);
                                    b.op(0x9F); // f64.sqrt
                                }
                                "Abs" => {
                                    if args[0].resolved_ty == Type::Int {
                                        let t = b.alloc_local(VAL_I32);
                                        self.emit_expr(b, &args[0], None);
                                        b.op_u32(0x22, t);
                                        b.i32_const(0);
                                        b.op(0x48); // lt_s
                                        b.op(0x04); b.op(VAL_I32);
                                        b.i32_const(0); b.op_u32(0x20, t); b.op(0x6B);
                                        b.op(0x05);
                                        b.op_u32(0x20, t);
                                        b.op(0x0B);
                                    } else {
                                        self.emit_expr(b, &args[0], Some(&Type::Double));
                                        self.emit_coerce(b, &args[0].resolved_ty, &Type::Double);
                                        b.op(0x99); // f64.abs
                                    }
                                }
                                "Min" => {
                                    self.emit_expr(b, &args[0], Some(&Type::Double));
                                    self.emit_coerce(b, &args[0].resolved_ty, &Type::Double);
                                    self.emit_expr(b, &args[1], Some(&Type::Double));
                                    self.emit_coerce(b, &args[1].resolved_ty, &Type::Double);
                                    b.op(0xA4); // f64.min
                                }
                                "Max" => {
                                    self.emit_expr(b, &args[0], Some(&Type::Double));
                                    self.emit_coerce(b, &args[0].resolved_ty, &Type::Double);
                                    self.emit_expr(b, &args[1], Some(&Type::Double));
                                    self.emit_coerce(b, &args[1].resolved_ty, &Type::Double);
                                    b.op(0xA5); // f64.max
                                }
                                "Floor" => {
                                    self.emit_expr(b, &args[0], Some(&Type::Double));
                                    self.emit_coerce(b, &args[0].resolved_ty, &Type::Double);
                                    b.op(0x9C);
                                }
                                "Ceil" => {
                                    self.emit_expr(b, &args[0], Some(&Type::Double));
                                    self.emit_coerce(b, &args[0].resolved_ty, &Type::Double);
                                    b.op(0x9B);
                                }
                                "Pow" => {
                                    self.emit_expr(b, &args[0], Some(&Type::Double));
                                    self.emit_coerce(b, &args[0].resolved_ty, &Type::Double);
                                    self.emit_expr(b, &args[1], Some(&Type::Double));
                                    self.emit_coerce(b, &args[1].resolved_ty, &Type::Double);
                                    let f = self.import_map["math_pow"];
                                    b.op_u32(0x10, f);
                                }
                                "Sin" => {
                                    self.emit_expr(b, &args[0], Some(&Type::Double));
                                    self.emit_coerce(b, &args[0].resolved_ty, &Type::Double);
                                    let f = self.import_map["math_sin"];
                                    b.op_u32(0x10, f);
                                }
                                "Cos" => {
                                    self.emit_expr(b, &args[0], Some(&Type::Double));
                                    self.emit_coerce(b, &args[0].resolved_ty, &Type::Double);
                                    let f = self.import_map["math_cos"];
                                    b.op_u32(0x10, f);
                                }
                                _ => b.f64_const(0.0),
                            }
                            return;
                        }
                        "Memory" => {
                            match name.as_str() {
                                "Alloc" => {
                                    self.emit_expr(b, &args[0], Some(&Type::Int));
                                    self.emit_coerce(b, &args[0].resolved_ty, &Type::Int);
                                    b.op_u32(0x10, self.fn_alloc);
                                }
                                "Free" => {
                                    // Bump allocator in WASM (no-op)
                                    self.emit_expr(b, &args[0], None);
                                    b.op(0x1A);
                                }
                                "ReadByte" => {
                                    self.emit_expr(b, &args[0], None);
                                    self.emit_expr(b, &args[1], Some(&Type::Int));
                                    b.op(0x6A);
                                    b.mem_op(0x2D, 0, 0);
                                }
                                "WriteByte" => {
                                    self.emit_expr(b, &args[0], None);
                                    self.emit_expr(b, &args[1], Some(&Type::Int));
                                    b.op(0x6A);
                                    self.emit_expr(b, &args[2], Some(&Type::Int));
                                    b.mem_op(0x3A, 0, 0);
                                }
                                _ => {}
                            }
                            return;
                        }
                        "UI" => {
                            match name.as_str() {
                                "Clear" => b.op_u32(0x10, self.import_map["ui_clear"]),
                                "Theme" => {
                                    self.emit_expr(b, &args[0], None);
                                    b.op_u32(0x10, self.import_map["ui_theme"]);
                                }
                                "Title" => {
                                    self.emit_expr(b, &args[0], None);
                                    b.op_u32(0x10, self.import_map["ui_title"]);
                                }
                                "Heading" => {
                                    self.emit_expr(b, &args[0], None);
                                    b.op_u32(0x10, self.import_map["ui_heading"]);
                                }
                                "Text" => {
                                    self.emit_expr(b, &args[0], None);
                                    b.op_u32(0x10, self.import_map["ui_text"]);
                                }
                                "Stat" => {
                                    self.emit_expr(b, &args[0], None);
                                    self.emit_expr(b, &args[1], None);
                                    self.emit_to_string(b, &args[1].resolved_ty);
                                    b.op_u32(0x10, self.import_map["ui_stat"]);
                                }
                                "Progress" => {
                                    self.emit_expr(b, &args[0], Some(&Type::Double));
                                    self.emit_coerce(b, &args[0].resolved_ty, &Type::Double);
                                    self.emit_expr(b, &args[1], Some(&Type::Double));
                                    self.emit_coerce(b, &args[1].resolved_ty, &Type::Double);
                                    b.op_u32(0x10, self.import_map["ui_progress"]);
                                }
                                "Button" => {
                                    self.emit_expr(b, &args[0], None);
                                    self.emit_expr(b, &args[1], None);
                                    b.op_u32(0x10, self.import_map["ui_button"]);
                                }
                                "Input" => {
                                    self.emit_expr(b, &args[0], None);
                                    self.emit_expr(b, &args[1], None);
                                    b.op_u32(0x10, self.import_map["ui_input"]);
                                }
                                "BeginRow" => b.op_u32(0x10, self.import_map["ui_begin_row"]),
                                "EndRow" => b.op_u32(0x10, self.import_map["ui_end_row"]),
                                "BeginCol" => b.op_u32(0x10, self.import_map["ui_begin_col"]),
                                "EndCol" => b.op_u32(0x10, self.import_map["ui_end_col"]),
                                "BeginCard" => b.op_u32(0x10, self.import_map["ui_begin_card"]),
                                "EndCard" => b.op_u32(0x10, self.import_map["ui_end_card"]),
                                "Divider" => b.op_u32(0x10, self.import_map["ui_divider"]),
                                "Start" => {
                                    self.emit_expr(b, &args[0], None);
                                    let rc = self.render_cb_global.unwrap();
                                    b.op_u32(0x24, rc);
                                    b.op_u32(0x10, self.import_map["ui_clear"]);
                                    b.op_u32(0x23, rc);
                                    b.op_u32(0x10, self.fn_ui_dispatch);
                                }
                                _ => {}
                            }
                            return;
                        }
                        sname if self.checked.structs.contains_key(sname) => {
                            let sig = self.checked.structs[sname].methods[name].clone();
                            let fidx = self.func_idx[&sig.c_name];
                            for (a, (_, pty)) in args.iter().zip(sig.params.iter()) {
                                self.emit_expr(b, a, Some(pty));
                                self.emit_coerce(b, &a.resolved_ty, pty);
                            }
                            b.op_u32(0x10, fidx);
                            return;
                        }
                        _ => {}
                    }
                }
            }

            // Instance method or array.Add
            match &target.resolved_ty {
                Type::Array(elem) if name == "Add" => {
                    let esz = self.type_size(elem) as i32;
                    let slot = b.alloc_local(VAL_I32);
                    self.emit_expr(b, target, None);
                    b.i32_const(esz);
                    b.op_u32(0x10, self.fn_arr_grow);
                    b.op_u32(0x21, slot);
                    self.emit_expr(b, &args[0], Some(elem));
                    self.emit_coerce(b, &args[0].resolved_ty, elem);
                    if matches!(elem.as_ref(), Type::Struct(_)) {
                        let tmp = b.alloc_local(VAL_I32);
                        b.op_u32(0x21, tmp);
                        b.op_u32(0x20, slot);
                        b.op_u32(0x20, tmp);
                        b.i32_const(esz);
                        b.op_u32(0x10, self.fn_memcpy);
                    } else {
                        let val_l = b.alloc_local(self.wasm_val_type(elem));
                        b.op_u32(0x21, val_l);
                        b.op_u32(0x20, slot);
                        b.op_u32(0x20, val_l);
                        self.emit_store_at(b, elem);
                    }
                    return;
                }
                Type::Struct(sname) => {
                    let sig = self.checked.structs[sname].methods[name].clone();
                    let fidx = self.func_idx[&sig.c_name];
                    if !sig.is_static {
                        self.emit_expr(b, target, None);
                    }
                    for (a, (_, pty)) in args.iter().zip(sig.params.iter()) {
                        self.emit_expr(b, a, Some(pty));
                        self.emit_coerce(b, &a.resolved_ty, pty);
                    }
                    b.op_u32(0x10, fidx);
                    return;
                }
                Type::Ptr(inner) => {
                    if let Type::Struct(sname) = inner.as_ref() {
                        let sig = self.checked.structs[sname].methods[name].clone();
                        let fidx = self.func_idx[&sig.c_name];
                        self.emit_expr(b, target, None);
                        for (a, (_, pty)) in args.iter().zip(sig.params.iter()) {
                            self.emit_expr(b, a, Some(pty));
                            self.emit_coerce(b, &a.resolved_ty, pty);
                        }
                        b.op_u32(0x10, fidx);
                        return;
                    }
                }
                _ => {}
            }
        }

        if let ExprKind::Ident(fname) = &callee.kind {
            if fname == "print" || fname == "println" {
                self.emit_print(b, args.first(), true);
                return;
            }
            if let Some(sig) = self.checked.funcs.get(fname) {
                if sig.is_extern {
                    // Extern C calls aren't available in sandboxed WASM — return default value safely
                    if sig.ret_ty != Type::Void {
                        self.emit_default_val(b, &sig.ret_ty);
                    }
                    return;
                }
                let fidx = self.func_idx[&sig.c_name];
                for (a, (_, pty)) in args.iter().zip(sig.params.iter()) {
                    self.emit_expr(b, a, Some(pty));
                    self.emit_coerce(b, &a.resolved_ty, pty);
                }
                b.op_u32(0x10, fidx);
            }
        }
    }

    fn encode_module(&self) -> Vec<u8> {
        let mut out = Vec::new();
        // Magic + version 1
        out.extend_from_slice(&[0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00]);

        // Section 1: Type
        {
            let mut sec = Vec::new();
            leb_u32(&mut sec, self.types.len() as u32);
            for ft in &self.types {
                sec.push(0x60);
                leb_u32(&mut sec, ft.params.len() as u32);
                sec.extend_from_slice(&ft.params);
                leb_u32(&mut sec, ft.results.len() as u32);
                sec.extend_from_slice(&ft.results);
            }
            write_section(&mut out, 1, &sec);
        }

        // Section 2: Import
        {
            let mut sec = Vec::new();
            leb_u32(&mut sec, self.imports.len() as u32);
            for imp in &self.imports {
                write_str(&mut sec, "env");
                write_str(&mut sec, imp.name);
                sec.push(0x00); // func import
                let tidx = self.type_map[&imp.ty];
                leb_u32(&mut sec, tidx);
            }
            write_section(&mut out, 2, &sec);
        }

        // Section 3: Function
        {
            let mut sec = Vec::new();
            leb_u32(&mut sec, self.func_type_indices.len() as u32);
            for &tidx in &self.func_type_indices {
                leb_u32(&mut sec, tidx);
            }
            write_section(&mut out, 3, &sec);
        }

        // Section 5: Memory (min 8 pages = 512 KiB, max 1024 pages = 64 MiB)
        {
            let mut sec = Vec::new();
            leb_u32(&mut sec, 1);
            sec.push(0x01); // has max
            leb_u32(&mut sec, 8);
            leb_u32(&mut sec, 1024);
            write_section(&mut out, 5, &sec);
        }

        // Section 6: Global
        {
            let mut sec = Vec::new();
            leb_u32(&mut sec, self.global_types.len() as u32);
            for ((vty, is_mut), init) in self.global_types.iter().zip(self.global_init_exprs.iter()) {
                sec.push(*vty);
                sec.push(if *is_mut { 0x01 } else { 0x00 });
                sec.extend_from_slice(init);
                sec.push(0x0B);
            }
            write_section(&mut out, 6, &sec);
        }

        // Section 7: Export
        {
            let mut sec = Vec::new();
            leb_u32(&mut sec, self.exports.len() as u32);
            for (name, kind, idx) in &self.exports {
                write_str(&mut sec, name);
                sec.push(*kind);
                leb_u32(&mut sec, *idx);
            }
            write_section(&mut out, 7, &sec);
        }

        // Section 10: Code
        {
            let mut sec = Vec::new();
            leb_u32(&mut sec, self.func_bodies.len() as u32);
            for body in &self.func_bodies {
                leb_u32(&mut sec, body.len() as u32);
                sec.extend_from_slice(body);
            }
            write_section(&mut out, 10, &sec);
        }

        // Section 11: Data
        {
            let mut sec = Vec::new();
            leb_u32(&mut sec, 1);
            sec.push(0x00); // memory 0 active segment
            sec.extend_from_slice(&const_init_i32(1024));
            sec.push(0x0B);
            leb_u32(&mut sec, self.data_bytes.len() as u32);
            sec.extend_from_slice(&self.data_bytes);
            write_section(&mut out, 11, &sec);
        }

        out
    }
}

fn const_init_i32(v: i32) -> Vec<u8> {
    let mut b = vec![0x41];
    leb_i32(&mut b, v);
    b
}

fn const_init_i64(v: i64) -> Vec<u8> {
    let mut b = vec![0x42];
    leb_i64(&mut b, v);
    b
}

fn const_init_f32(v: f32) -> Vec<u8> {
    let mut b = vec![0x43];
    b.extend_from_slice(&v.to_le_bytes());
    b
}

fn const_init_f64(v: f64) -> Vec<u8> {
    let mut b = vec![0x44];
    b.extend_from_slice(&v.to_le_bytes());
    b
}

fn write_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
    out.push(id);
    leb_u32(out, payload.len() as u32);
    out.extend_from_slice(payload);
}

fn write_str(out: &mut Vec<u8>, s: &str) {
    leb_u32(out, s.len() as u32);
    out.extend_from_slice(s.as_bytes());
}

fn leb_u32(out: &mut Vec<u8>, mut val: u32) {
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if val == 0 {
            break;
        }
    }
}

fn leb_i32(out: &mut Vec<u8>, mut val: i32) {
    loop {
        let byte = (val & 0x7F) as u8;
        val >>= 7;
        let done = (val == 0 && (byte & 0x40) == 0) || (val == -1 && (byte & 0x40) != 0);
        if done {
            out.push(byte);
            break;
        } else {
            out.push(byte | 0x80);
        }
    }
}

fn leb_i64(out: &mut Vec<u8>, mut val: i64) {
    loop {
        let byte = (val & 0x7F) as u8;
        val >>= 7;
        let done = (val == 0 && (byte & 0x40) == 0) || (val == -1 && (byte & 0x40) != 0);
        if done {
            out.push(byte);
            break;
        } else {
            out.push(byte | 0x80);
        }
    }
}
