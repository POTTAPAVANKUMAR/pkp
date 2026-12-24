use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::checker::CheckedProgram;
use crate::codegen_c::COutput;
use crate::codegen_wasm::generate_wasm;

pub fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    let mut i = 0;
    while i < data.len() {
        let b0 = data[i];
        let b1 = if i + 1 < data.len() { data[i + 1] } else { 0 };
        let b2 = if i + 2 < data.len() { data[i + 2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if i + 1 < data.len() {
            TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if i + 2 < data.len() {
            TABLE[(b2 & 0x3F) as usize] as char
        } else {
            '='
        });
        i += 3;
    }
    out
}

pub fn find_c_compiler() -> Option<&'static str> {
    for cc in ["clang", "gcc", "cc"] {
        if Command::new(cc).arg("--version").output().is_ok() {
            return Some(cc);
        }
    }
    None
}

pub fn compile_native_binary(
    c_out: &COutput,
    out_dir: &Path,
    bin_name: &str,
    debug: bool,
) -> Result<PathBuf, String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("Failed to create {}: {}", out_dir.display(), e))?;
    let h_path = out_dir.join("pkp_app.h");
    let c_path = out_dir.join("app.c");
    let bin_path = out_dir.join(bin_name);
    fs::write(&h_path, &c_out.header).map_err(|e| e.to_string())?;
    fs::write(&c_path, &c_out.source).map_err(|e| e.to_string())?;

    let cc = find_c_compiler().ok_or_else(|| "No C compiler found (install clang or gcc)".to_string())?;
    let mut cmd = Command::new(cc);
    cmd.arg(&c_path)
        .arg("-std=c11")
        .arg(if debug { "-O0" } else { "-O2" })
        .arg("-I")
        .arg(out_dir)
        .arg("-o")
        .arg(&bin_path)
        .arg("-lm");
    if debug {
        cmd.arg("-g");
    }

    let output = cmd.output().map_err(|e| format!("Failed to invoke {}: {}", cc, e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Native compilation via {} failed:\n{}", cc, stderr));
    }
    Ok(bin_path)
}

pub fn emit_c_target(c_out: &COutput, out_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("pkp_app.h"), &c_out.header).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("app.c"), &c_out.source).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn emit_desktop_target(
    c_out: &COutput,
    out_dir: &Path,
    app_name: &str,
    debug: bool,
) -> Result<PathBuf, String> {
    let bin_path = compile_native_binary(c_out, out_dir, app_name, debug)?;
    let cmake = format!(
        r#"cmake_minimum_required(VERSION 3.16)
project({app_name} C)
set(CMAKE_C_STANDARD 11)

add_executable({app_name} app.c)
target_include_directories({app_name} PRIVATE ${{CMAKE_CURRENT_SOURCE_DIR}})
if(UNIX AND NOT APPLE)
    target_link_libraries({app_name} PRIVATE m)
endif()
"#
    );
    let build_sh = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
CC="${{CC:-clang}}"
if ! command -v "$CC" >/dev/null 2>&1; then CC="gcc"; fi
"$CC" -std=c11 -O2 -I. app.c -o {app_name} -lm
echo "Built desktop binary: ./{app_name}"
"#
    );
    fs::write(out_dir.join("CMakeLists.txt"), cmake).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("build_desktop.sh"), build_sh).map_err(|e| e.to_string())?;
    Ok(bin_path)
}

pub fn emit_web_target(
    checked: &CheckedProgram,
    out_dir: &Path,
    app_name: &str,
) -> Result<(PathBuf, PathBuf), String> {
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let wasm = generate_wasm(checked);
    let wasm_path = out_dir.join("app.wasm");
    fs::write(&wasm_path, &wasm).map_err(|e| e.to_string())?;

    let js = PKP_WEB_JS;
    fs::write(out_dir.join("pkp_web.js"), js).map_err(|e| e.to_string())?;

    let b64 = base64_encode(&wasm);
    let kb = wasm.len();
    let has_ui = if checked.uses_ui { "true" } else { "false" };
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>{app_name} — PKP WebAssembly</title>
<style>
  :root {{
    color-scheme: dark;
    --bg: #0f1117;
    --surface: #181c27;
    --card: #1f2535;
    --border: #2e364f;
    --text: #eef1f8;
    --muted: #9aa4be;
    --accent: #6c8cff;
    --accent-hover: #839eff;
    --console-bg: #090b10;
  }}
  :root[data-theme="light"] {{
    color-scheme: light;
    --bg: #f4f6fb;
    --surface: #ffffff;
    --card: #f9fafd;
    --border: #dce2ef;
    --text: #151924;
    --muted: #5e6880;
    --accent: #3d63f5;
    --accent-hover: #2d51e0;
    --console-bg: #111520;
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    min-height: 100vh;
    font-family: Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    background: radial-gradient(circle at top, rgba(108,140,255,0.12), transparent 48%), var(--bg);
    color: var(--text);
    display: flex;
    flex-direction: column;
    align-items: center;
    padding: 32px 16px;
  }}
  .shell {{
    width: 100%;
    max-width: 720px;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 18px;
    overflow: hidden;
    box-shadow: 0 24px 60px rgba(0,0,0,0.32);
  }}
  .topbar {{
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 14px 20px;
    border-bottom: 1px solid var(--border);
    font-size: 13px;
    color: var(--muted);
  }}
  .badge {{
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-weight: 600;
    color: var(--text);
  }}
  .dot {{
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: #3dd68c;
    box-shadow: 0 0 10px rgba(61,214,140,0.65);
  }}
  #pkp-root {{
    padding: 24px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }}
  .pkp-title {{ margin: 0; font-size: 28px; font-weight: 700; letter-spacing: -0.02em; }}
  .pkp-heading {{ margin: 6px 0 0; font-size: 19px; font-weight: 600; color: var(--text); }}
  .pkp-text {{ margin: 0; font-size: 15px; line-height: 1.5; color: var(--muted); }}
  .pkp-stat {{
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 12px;
    padding: 14px 18px;
  }}
  .pkp-stat-label {{ font-size: 13px; color: var(--muted); font-weight: 500; }}
  .pkp-stat-val {{ font-size: 28px; font-weight: 700; font-variant-numeric: tabular-nums; color: var(--accent); }}
  .pkp-progress-track {{
    width: 100%;
    height: 10px;
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 999px;
    overflow: hidden;
  }}
  .pkp-progress-fill {{
    height: 100%;
    background: linear-gradient(90deg, var(--accent), #3dd68c);
    border-radius: 999px;
    transition: width 160ms ease;
  }}
  .pkp-row {{ display: flex; flex-wrap: wrap; gap: 10px; align-items: center; }}
  .pkp-col {{ display: flex; flex-direction: column; gap: 10px; }}
  .pkp-card {{
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 14px;
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }}
  .pkp-btn {{
    appearance: none;
    border: 1px solid transparent;
    border-radius: 10px;
    padding: 10px 18px;
    font-size: 14px;
    font-weight: 600;
    cursor: pointer;
    background: var(--accent);
    color: #fff;
    transition: transform 80ms ease, background 120ms ease;
  }}
  .pkp-btn:hover {{ background: var(--accent-hover); }}
  .pkp-btn:active {{ transform: translateY(1px); }}
  .pkp-input {{
    width: 100%;
    padding: 11px 14px;
    border-radius: 10px;
    border: 1px solid var(--border);
    background: var(--card);
    color: var(--text);
    font-size: 14px;
    outline: none;
  }}
  .pkp-input:focus {{ border-color: var(--accent); }}
  .pkp-divider {{ height: 1px; background: var(--border); border: none; margin: 4px 0; }}
  .console-wrap {{
    border-top: 1px solid var(--border);
    background: var(--console-bg);
    padding: 14px 20px;
    color: #d6e2ff;
  }}
  .console-label {{ font-size: 11px; text-transform: uppercase; letter-spacing: 0.08em; color: #7f8ca8; margin-bottom: 8px; }}
  #pkp-console {{
    margin: 0;
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    font-size: 13px;
    line-height: 1.5;
    white-space: pre-wrap;
    min-height: 24px;
  }}
  .hidden {{ display: none !important; }}
</style>
</head>
<body>
  <main class="shell">
    <header class="topbar">
      <div class="badge"><span class="dot"></span>{app_name}.pkp</div>
      <div>Compiled to WebAssembly • {kb} bytes</div>
    </header>
    <section id="pkp-root" class="{ui_hidden}"></section>
    <section id="pkp-console-wrap" class="console-wrap hidden">
      <div class="console-label">Console Output</div>
      <pre id="pkp-console"></pre>
    </section>
  </main>
  <script src="pkp_web.js"></script>
  <script>
    const PKP_WASM_BASE64 = "{b64}";
    window.runPkpWasm({{
      wasmUrl: "app.wasm",
      wasmBase64: PKP_WASM_BASE64,
      rootEl: document.getElementById("pkp-root"),
      consoleWrapEl: document.getElementById("pkp-console-wrap"),
      consoleEl: document.getElementById("pkp-console"),
      hasUi: {has_ui}
    }});
  </script>
</body>
</html>
"#,
        ui_hidden = if checked.uses_ui { "" } else { "hidden" }
    );

    let html_path = out_dir.join("index.html");
    fs::write(&html_path, html).map_err(|e| e.to_string())?;
    Ok((wasm_path, html_path))
}

pub fn emit_ios_target(c_out: &COutput, out_dir: &Path, app_name: &str) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("pkp_app.h"), &c_out.header).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("app.c"), &c_out.source).map_err(|e| e.to_string())?;

    let swift = format!(
        r#"// SwiftUI Host Bridge for {app_name}.pkp
// Add libpkpapp.a and pkp_app.h (via Bridging Header) to your Xcode iOS target.
import SwiftUI

enum PkpNode: Identifiable {{
    case title(UUID, String)
    case heading(UUID, String)
    case text(UUID, String)
    case stat(UUID, String, String)
    case progress(UUID, Double, Double)
    case button(UUID, String, Int32)
    case input(UUID, String, Int32)
    case divider(UUID)

    var id: UUID {{
        switch self {{
        case .title(let id, _), .heading(let id, _), .text(let id, _),
             .stat(let id, _, _), .progress(let id, _, _),
             .button(let id, _, _), .input(let id, _, _), .divider(let id):
            return id
        }}
    }}
}}

final class PkpEngine: ObservableObject {{
    static let shared = PkpEngine()
    @Published var nodes: [PkpNode] = []
    @Published var consoleLog: String = ""
    @Published var isDark: Bool = true
    @Published var inputValues: [Int32: String] = [:]

    private var callbacks = pkp_ui_callbacks_t(
        on_print: {{ ptr, nl in
            let s = ptr.map {{ String(cString: $0) }} ?? ""
            DispatchQueue.main.async {{
                PkpEngine.shared.consoleLog += nl ? s + "\n" : s
            }}
        }},
        on_clear: {{ PkpEngine.shared.nodes.removeAll() }},
        on_theme: {{ ptr in
            let t = ptr.map {{ String(cString: $0) }} ?? "dark"
            PkpEngine.shared.isDark = (t != "light")
        }},
        on_title: {{ ptr in
            PkpEngine.shared.nodes.append(.title(UUID(), ptr.map {{ String(cString: $0) }} ?? ""))
        }},
        on_heading: {{ ptr in
            PkpEngine.shared.nodes.append(.heading(UUID(), ptr.map {{ String(cString: $0) }} ?? ""))
        }},
        on_text: {{ ptr in
            PkpEngine.shared.nodes.append(.text(UUID(), ptr.map {{ String(cString: $0) }} ?? ""))
        }},
        on_stat: {{ lp, vp in
            let l = lp.map {{ String(cString: $0) }} ?? ""
            let v = vp.map {{ String(cString: $0) }} ?? ""
            PkpEngine.shared.nodes.append(.stat(UUID(), l, v))
        }},
        on_progress: {{ val, maxVal in
            PkpEngine.shared.nodes.append(.progress(UUID(), val, maxVal))
        }},
        on_button: {{ lp, cb in
            PkpEngine.shared.nodes.append(.button(UUID(), lp.map {{ String(cString: $0) }} ?? "", cb))
        }},
        on_input: {{ pp, cb in
            PkpEngine.shared.nodes.append(.input(UUID(), pp.map {{ String(cString: $0) }} ?? "", cb))
        }},
        on_begin_row: {{}}, on_end_row: {{}},
        on_begin_col: {{}}, on_end_col: {{}},
        on_begin_card: {{}}, on_end_card: {{}},
        on_divider: {{ PkpEngine.shared.nodes.append(.divider(UUID())) }}
    )

    func start() {{
        pkp_set_ui_callbacks(&callbacks)
        pkp_main()
    }}

    func dispatch(_ cb: Int32) {{
        nodes.removeAll()
        pkp_ui_dispatch(cb)
    }}

    func dispatchText(_ cb: Int32, value: String) {{
        nodes.removeAll()
        value.withCString {{ pkp_ui_dispatch_str(cb, $0) }}
    }}
}}

struct ContentView: View {{
    @ObservedObject var engine = PkpEngine.shared

    var body: some View {{
        ScrollView {{
            VStack(alignment: .leading, spacing: 14) {{
                ForEach(engine.nodes) {{ node in
                    switch node {{
                    case .title(_, let s): Text(s).font(.largeTitle.bold())
                    case .heading(_, let s): Text(s).font(.title2.bold())
                    case .text(_, let s): Text(s).foregroundColor(.secondary)
                    case .stat(_, let l, let v):
                        HStack {{
                            Text(l).foregroundColor(.secondary)
                            Spacer()
                            Text(v).font(.title.bold())
                        }}.padding().background(Color.secondary.opacity(0.12)).cornerRadius(12)
                    case .progress(_, let v, let m):
                        ProgressView(value: m > 0 ? v / m : 0)
                    case .button(_, let label, let cb):
                        Button(label) {{ engine.dispatch(cb) }}.buttonStyle(.borderedProminent)
                    case .input(_, let ph, let cb):
                        TextField(ph, text: Binding(
                            get: {{ engine.inputValues[cb] ?? "" }},
                            set: {{ newVal in
                                engine.inputValues[cb] = newVal
                                engine.dispatchText(cb, value: newVal)
                            }}
                        )).textFieldStyle(.roundedBorder)
                    case .divider(_): Divider()
                    }}
                }}
            }}.padding()
        }}
        .preferredColorScheme(engine.isDark ? .dark : .light)
        .onAppear {{ engine.start() }}
    }}
}}
"#
    );

    let build_sh = r#"#!/usr/bin/env bash
# Run this on macOS with Xcode Command Line Tools installed to build the static iOS library.
set -euo pipefail
mkdir -p build/ios-device build/ios-sim
xcrun --sdk iphoneos clang -std=c11 -O2 -DPKP_NO_MAIN -arch arm64 -I. -c app.c -o build/ios-device/app.o
ar rcs build/ios-device/libpkpapp.a build/ios-device/app.o
xcrun --sdk iphonesimulator clang -std=c11 -O2 -DPKP_NO_MAIN -arch arm64 -I. -c app.c -o build/ios-sim/app.o
ar rcs build/ios-sim/libpkpapp.a build/ios-sim/app.o
echo "Built build/ios-device/libpkpapp.a and build/ios-sim/libpkpapp.a"
"#;

    fs::write(out_dir.join("PkpBridge.swift"), swift).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("build_ios.sh"), build_sh).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn emit_android_target(c_out: &COutput, out_dir: &Path, app_name: &str) -> Result<(), String> {
    fs::create_dir_all(out_dir.join("app/src/main/cpp")).map_err(|e| e.to_string())?;
    fs::create_dir_all(out_dir.join("app/src/main/java/dev/pkp/app")).map_err(|e| e.to_string())?;

    let cpp_dir = out_dir.join("app/src/main/cpp");
    fs::write(cpp_dir.join("pkp_app.h"), &c_out.header).map_err(|e| e.to_string())?;
    fs::write(cpp_dir.join("app.c"), &c_out.source).map_err(|e| e.to_string())?;

    let jni = r#"#include <jni.h>
#include "pkp_app.h"

static JavaVM* g_vm = NULL;
static jobject g_bridge = NULL;

static JNIEnv* get_env(void) {
    JNIEnv* env = NULL;
    if (g_vm && (*g_vm)->GetEnv(g_vm, (void**)&env, JNI_VERSION_1_6) == JNI_OK) {
        return env;
    }
    return NULL;
}

static void call_str(const char* method, const char* s) {
    JNIEnv* env = get_env();
    if (!env || !g_bridge) return;
    jclass cls = (*env)->GetObjectClass(env, g_bridge);
    jmethodID mid = (*env)->GetMethodID(env, cls, method, "(Ljava/lang/String;)V");
    if (mid) {
        jstring js = (*env)->NewStringUTF(env, s ? s : "");
        (*env)->CallVoidMethod(env, g_bridge, mid, js);
        (*env)->DeleteLocalRef(env, js);
    }
}

static void call_str_int(const char* method, const char* s, int32_t cb) {
    JNIEnv* env = get_env();
    if (!env || !g_bridge) return;
    jclass cls = (*env)->GetObjectClass(env, g_bridge);
    jmethodID mid = (*env)->GetMethodID(env, cls, method, "(Ljava/lang/String;I)V");
    if (mid) {
        jstring js = (*env)->NewStringUTF(env, s ? s : "");
        (*env)->CallVoidMethod(env, g_bridge, mid, js, cb);
        (*env)->DeleteLocalRef(env, js);
    }
}

static void call_void(const char* method) {
    JNIEnv* env = get_env();
    if (!env || !g_bridge) return;
    jclass cls = (*env)->GetObjectClass(env, g_bridge);
    jmethodID mid = (*env)->GetMethodID(env, cls, method, "()V");
    if (mid) (*env)->CallVoidMethod(env, g_bridge, mid);
}

static void on_print(const char* s, bool nl) { (void)nl; call_str("onPrint", s); }
static void on_clear(void) { call_void("onClear"); }
static void on_theme(const char* t) { call_str("onTheme", t); }
static void on_title(const char* t) { call_str("onTitle", t); }
static void on_heading(const char* t) { call_str("onHeading", t); }
static void on_text(const char* t) { call_str("onText", t); }
static void on_stat(const char* l, const char* v) {
    JNIEnv* env = get_env();
    if (!env || !g_bridge) return;
    jclass cls = (*env)->GetObjectClass(env, g_bridge);
    jmethodID mid = (*env)->GetMethodID(env, cls, "onStat", "(Ljava/lang/String;Ljava/lang/String;)V");
    if (mid) {
        jstring jl = (*env)->NewStringUTF(env, l ? l : "");
        jstring jv = (*env)->NewStringUTF(env, v ? v : "");
        (*env)->CallVoidMethod(env, g_bridge, mid, jl, jv);
        (*env)->DeleteLocalRef(env, jl);
        (*env)->DeleteLocalRef(env, jv);
    }
}
static void on_progress(double val, double max_val) {
    JNIEnv* env = get_env();
    if (!env || !g_bridge) return;
    jclass cls = (*env)->GetObjectClass(env, g_bridge);
    jmethodID mid = (*env)->GetMethodID(env, cls, "onProgress", "(DD)V");
    if (mid) (*env)->CallVoidMethod(env, g_bridge, mid, val, max_val);
}
static void on_button(const char* l, int32_t cb) { call_str_int("onButton", l, cb); }
static void on_input(const char* p, int32_t cb) { call_str_int("onInput", p, cb); }
static void on_divider(void) { call_void("onDivider"); }

static pkp_ui_callbacks_t g_cb = {
    on_print, on_clear, on_theme, on_title, on_heading, on_text,
    on_stat, on_progress, on_button, on_input,
    NULL, NULL, NULL, NULL, NULL, NULL, on_divider
};

JNIEXPORT void JNICALL
Java_dev_pkp_app_PkpBridge_nativeStart(JNIEnv* env, jobject thiz) {
    (*env)->GetJavaVM(env, &g_vm);
    if (g_bridge) (*env)->DeleteGlobalRef(env, g_bridge);
    g_bridge = (*env)->NewGlobalRef(env, thiz);
    pkp_set_ui_callbacks(&g_cb);
    pkp_main();
}

JNIEXPORT void JNICALL
Java_dev_pkp_app_PkpBridge_nativeDispatch(JNIEnv* env, jobject thiz, jint cb_id) {
    (void)env; (void)thiz;
    pkp_ui_dispatch((int32_t)cb_id);
}

JNIEXPORT void JNICALL
Java_dev_pkp_app_PkpBridge_nativeDispatchText(JNIEnv* env, jobject thiz, jint cb_id, jstring val) {
    (void)thiz;
    const char* utf = (*env)->GetStringUTFChars(env, val, NULL);
    pkp_ui_dispatch_str((int32_t)cb_id, utf);
    (*env)->ReleaseStringUTFChars(env, val, utf);
}
"#;
    fs::write(cpp_dir.join("pkp_jni.c"), jni).map_err(|e| e.to_string())?;

    let cmake = format!(
        r#"cmake_minimum_required(VERSION 3.22.1)
project("{app_name}" C)
add_library(pkpapp SHARED app.c pkp_jni.c)
target_compile_definitions(pkpapp PRIVATE PKP_NO_MAIN)
target_include_directories(pkpapp PRIVATE ${{CMAKE_CURRENT_SOURCE_DIR}})
target_link_libraries(pkpapp m)
"#
    );
    fs::write(cpp_dir.join("CMakeLists.txt"), cmake).map_err(|e| e.to_string())?;

    let kotlin = format!(
        r#"package dev.pkp.app

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

sealed class PkpNode {{
    data class Title(val text: String) : PkpNode()
    data class Heading(val text: String) : PkpNode()
    data class Text(val text: String) : PkpNode()
    data class Stat(val label: String, val value: String) : PkpNode()
    data class Progress(val value: Double, val max: Double) : PkpNode()
    data class Button(val label: String, val cbId: Int) : PkpNode()
    data class Input(val placeholder: String, val cbId: Int) : PkpNode()
    object Divider : PkpNode()
}}

class PkpBridge {{
    companion object {{
        init {{ System.loadLibrary("pkpapp") }}
    }}
    val nodes = mutableStateListOf<PkpNode>()
    val inputs = mutableStateMapOf<Int, String>()
    var isDark by mutableStateOf(true)

    external fun nativeStart()
    external fun nativeDispatch(cbId: Int)
    external fun nativeDispatchText(cbId: Int, value: String)

    fun onPrint(s: String) {{ println("[{app_name}] $s") }}
    fun onClear() {{ nodes.clear() }}
    fun onTheme(t: String) {{ isDark = t != "light" }}
    fun onTitle(s: String) {{ nodes.add(PkpNode.Title(s)) }}
    fun onHeading(s: String) {{ nodes.add(PkpNode.Heading(s)) }}
    fun onText(s: String) {{ nodes.add(PkpNode.Text(s)) }}
    fun onStat(l: String, v: String) {{ nodes.add(PkpNode.Stat(l, v)) }}
    fun onProgress(v: Double, m: Double) {{ nodes.add(PkpNode.Progress(v, m)) }}
    fun onButton(l: String, cb: Int) {{ nodes.add(PkpNode.Button(l, cb)) }}
    fun onInput(p: String, cb: Int) {{ nodes.add(PkpNode.Input(p, cb)) }}
    fun onDivider() {{ nodes.add(PkpNode.Divider) }}
}}

class MainActivity : ComponentActivity() {{
    private val bridge = PkpBridge()
    override fun onCreate(savedInstanceState: Bundle?) {{
        super.onCreate(savedInstanceState)
        bridge.nativeStart()
        setContent {{
            MaterialTheme(colorScheme = if (bridge.isDark) darkColorScheme() else lightColorScheme()) {{
                Surface(modifier = Modifier.fillMaxSize()) {{
                    Column(modifier = Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {{
                        bridge.nodes.forEach {{ node ->
                            when (node) {{
                                is PkpNode.Title -> Text(node.text, style = MaterialTheme.typography.headlineLarge)
                                is PkpNode.Heading -> Text(node.text, style = MaterialTheme.typography.titleLarge)
                                is PkpNode.Text -> Text(node.text)
                                is PkpNode.Stat -> Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {{
                                    Text(node.label)
                                    Text(node.value, style = MaterialTheme.typography.headlineSmall)
                                }}
                                is PkpNode.Progress -> LinearProgressIndicator(
                                    progress = {{ if (node.max > 0) (node.value / node.max).toFloat().coerceIn(0f, 1f) else 0f }},
                                    modifier = Modifier.fillMaxWidth()
                                )
                                is PkpNode.Button -> Button(onClick = {{
                                    bridge.nodes.clear()
                                    bridge.nativeDispatch(node.cbId)
                                }}) {{ Text(node.label) }}
                                is PkpNode.Input -> OutlinedTextField(
                                    value = bridge.inputs[node.cbId] ?: "",
                                    onValueChange = {{
                                        bridge.inputs[node.cbId] = it
                                        bridge.nodes.clear()
                                        bridge.nativeDispatchText(node.cbId, it)
                                    }},
                                    label = {{ Text(node.placeholder) }},
                                    modifier = Modifier.fillMaxWidth()
                                )
                                is PkpNode.Divider -> HorizontalDivider()
                            }}
                        }}
                    }}
                }}
            }}
        }}
    }}
}}
"#
    );
    fs::write(
        out_dir.join("app/src/main/java/dev/pkp/app/MainActivity.kt"),
        kotlin,
    )
    .map_err(|e| e.to_string())?;

    let gradle = format!(
        r#"plugins {{
    id("com.android.application") version "8.7.0"
    id("org.jetbrains.kotlin.android") version "2.0.0"
}}

android {{
    namespace = "dev.pkp.app"
    compileSdk = 35
    defaultConfig {{
        applicationId = "dev.pkp.{}"
        minSdk = 24
        targetSdk = 35
        externalNativeBuild {{ cmake {{ arguments += "-DANDROID_STL=none" }} }}
    }}
    externalNativeBuild {{
        cmake {{ path = file("src/main/cpp/CMakeLists.txt") }}
    }}
    buildFeatures {{ compose = true }}
}}
"#,
        app_name.to_lowercase().replace('-', "_")
    );
    fs::write(out_dir.join("app/build.gradle.kts"), gradle).map_err(|e| e.to_string())?;

    let manifest = r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <application android:label="PKP App">
        <activity android:name=".MainActivity" android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
"#;
    fs::write(out_dir.join("app/src/main/AndroidManifest.xml"), manifest)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub const PKP_WEB_JS: &str = r#"(function () {
  const decoder = new TextDecoder("utf-8");
  const encoder = new TextEncoder();

  function decodeBase64(b64) {
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return bytes;
  }

  function createRuntime(opts) {
    let memory = null;
    let exports = null;
    const rootEl = opts.rootEl;
    const consoleWrapEl = opts.consoleWrapEl;
    const consoleEl = opts.consoleEl;
    let containerStack = [];
    let inputState = new Map();
    let activeInputCb = null;
    let consoleBuf = "";

    function readCStr(ptr) {
      if (!ptr || !memory) return "";
      const u8 = new Uint8Array(memory.buffer);
      let end = ptr;
      while (end < u8.length && u8[end] !== 0) end++;
      return decoder.decode(u8.subarray(ptr, end));
    }

    function writeCStr(str) {
      const bytes = encoder.encode(String(str));
      const ptr = exports.pkp_alloc(bytes.length + 1);
      const u8 = new Uint8Array(memory.buffer);
      u8.set(bytes, ptr);
      u8[ptr + bytes.length] = 0;
      return ptr;
    }

    function currentParent() {
      return containerStack.length ? containerStack[containerStack.length - 1] : rootEl;
    }

    function appendPrint(text, nl) {
      consoleBuf += nl ? text + "\n" : text;
      if (consoleWrapEl && consoleEl) {
        consoleWrapEl.classList.remove("hidden");
        consoleEl.textContent = consoleBuf;
      }
      if (opts.onPrint) opts.onPrint(text, !!nl);
    }

    function uiClear() {
      if (rootEl) rootEl.innerHTML = "";
      containerStack = [];
      if (opts.onClear) opts.onClear();
    }

    const env = {
      print_str: (ptr, nl) => appendPrint(readCStr(ptr), nl !== 0),
      print_i32: (v, nl) => appendPrint(String(v), nl !== 0),
      print_i64: (v, nl) => appendPrint(String(v), nl !== 0),
      print_f64: (v, nl) => appendPrint(Number.isInteger(v) ? String(v) : String(Number(v.toPrecision(12))), nl !== 0),
      print_bool: (v, nl) => appendPrint(v ? "true" : "false", nl !== 0),
      str_concat: (a, b) => writeCStr(readCStr(a) + readCStr(b)),
      str_from_i32: (v) => writeCStr(String(v)),
      str_from_i64: (v) => writeCStr(String(v)),
      str_from_f64: (v) => writeCStr(Number.isInteger(v) ? String(v) : String(Number(v.toPrecision(12)))),
      str_from_bool: (v) => writeCStr(v ? "true" : "false"),
      str_from_char: (v) => writeCStr(String.fromCharCode(v)),
      str_len: (p) => readCStr(p).length,
      str_eq: (a, b) => (readCStr(a) === readCStr(b) ? 1 : 0),
      math_pow: (a, b) => Math.pow(a, b),
      math_sin: (a) => Math.sin(a),
      math_cos: (a) => Math.cos(a),
      ui_clear: uiClear,
      ui_theme: (p) => {
        const t = readCStr(p) === "light" ? "light" : "dark";
        if (typeof document !== "undefined") document.documentElement.setAttribute("data-theme", t);
      },
      ui_title: (p) => {
        if (!rootEl) return;
        const el = document.createElement("h1");
        el.className = "pkp-title";
        el.textContent = readCStr(p);
        currentParent().appendChild(el);
      },
      ui_heading: (p) => {
        if (!rootEl) return;
        const el = document.createElement("h2");
        el.className = "pkp-heading";
        el.textContent = readCStr(p);
        currentParent().appendChild(el);
      },
      ui_text: (p) => {
        if (!rootEl) return;
        const el = document.createElement("p");
        el.className = "pkp-text";
        el.textContent = readCStr(p);
        currentParent().appendChild(el);
      },
      ui_stat: (lp, vp) => {
        if (!rootEl) return;
        const box = document.createElement("div");
        box.className = "pkp-stat";
        const l = document.createElement("span");
        l.className = "pkp-stat-label";
        l.textContent = readCStr(lp);
        const v = document.createElement("span");
        v.className = "pkp-stat-val";
        v.textContent = readCStr(vp);
        box.appendChild(l);
        box.appendChild(v);
        currentParent().appendChild(box);
      },
      ui_progress: (val, maxVal) => {
        if (!rootEl) return;
        const track = document.createElement("div");
        track.className = "pkp-progress-track";
        const fill = document.createElement("div");
        fill.className = "pkp-progress-fill";
        const pct = maxVal > 0 ? Math.max(0, Math.min(100, (val / maxVal) * 100)) : 0;
        fill.style.width = pct.toFixed(1) + "%";
        track.appendChild(fill);
        currentParent().appendChild(track);
      },
      ui_button: (lp, cb) => {
        if (!rootEl) return;
        const btn = document.createElement("button");
        btn.className = "pkp-btn";
        btn.textContent = readCStr(lp);
        btn.addEventListener("click", () => {
          uiClear();
          exports.pkp_ui_dispatch(cb);
        });
        currentParent().appendChild(btn);
      },
      ui_input: (pp, cb) => {
        if (!rootEl) return;
        const inp = document.createElement("input");
        inp.className = "pkp-input";
        inp.placeholder = readCStr(pp);
        inp.dataset.pkpCb = String(cb);
        inp.value = inputState.get(cb) || "";
        inp.addEventListener("input", (e) => {
          const val = e.target.value;
          const pos = e.target.selectionStart;
          inputState.set(cb, val);
          activeInputCb = cb;
          const ptr = writeCStr(val);
          uiClear();
          exports.pkp_ui_dispatch_str(cb, ptr);
          const restored = rootEl.querySelector(`input[data-pkp-cb="${cb}"]`);
          if (restored) {
            restored.focus();
            try { restored.setSelectionRange(pos, pos); } catch (_) {}
          }
        });
        currentParent().appendChild(inp);
        if (activeInputCb === cb && inputState.has(cb)) {
          // Focus handled by event handler
        }
      },
      ui_begin_row: () => {
        if (!rootEl) return;
        const el = document.createElement("div");
        el.className = "pkp-row";
        currentParent().appendChild(el);
        containerStack.push(el);
      },
      ui_end_row: () => { containerStack.pop(); },
      ui_begin_col: () => {
        if (!rootEl) return;
        const el = document.createElement("div");
        el.className = "pkp-col";
        currentParent().appendChild(el);
        containerStack.push(el);
      },
      ui_end_col: () => { containerStack.pop(); },
      ui_begin_card: () => {
        if (!rootEl) return;
        const el = document.createElement("div");
        el.className = "pkp-card";
        currentParent().appendChild(el);
        containerStack.push(el);
      },
      ui_end_card: () => { containerStack.pop(); },
      ui_divider: () => {
        if (!rootEl) return;
        const el = document.createElement("hr");
        el.className = "pkp-divider";
        currentParent().appendChild(el);
      }
    };

    return {
      env,
      bind(instance) {
        exports = instance.exports;
        memory = exports.memory;
        return { exports, writeCStr, readCStr };
      }
    };
  }

  async function runPkpWasm(opts) {
    const rt = createRuntime(opts);
    let instance;
    if (typeof location !== "undefined" && location.protocol.startsWith("http") && opts.wasmUrl) {
      try {
        const res = await fetch(opts.wasmUrl);
        if (!res.ok) throw new Error("HTTP " + res.status);
        const bytes = await res.arrayBuffer();
        ({ instance } = await WebAssembly.instantiate(bytes, { env: rt.env }));
      } catch (_) {
        const bytes = decodeBase64(opts.wasmBase64);
        ({ instance } = await WebAssembly.instantiate(bytes, { env: rt.env }));
      }
    } else {
      const bytes = decodeBase64(opts.wasmBase64);
      ({ instance } = await WebAssembly.instantiate(bytes, { env: rt.env }));
    }
    const api = rt.bind(instance);
    api.exports.pkp_main();
    return api;
  }

  if (typeof window !== "undefined") {
    window.runPkpWasm = runPkpWasm;
    window.createPkpRuntime = createRuntime;
  }
  if (typeof module !== "undefined" && module.exports) {
    module.exports = { createPkpRuntime: createRuntime };
  }
})();
"#;
