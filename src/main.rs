mod ast;
mod checker;
mod codegen_c;
mod codegen_wasm;
mod lexer;
mod parser;
mod targets;
mod token;

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use ast::Program;
use checker::{CheckedProgram, Checker};
use codegen_c::generate_c;
use codegen_wasm::generate_wasm;
use lexer::Lexer;
use parser::Parser;

const VERSION: &str = "0.1.0";

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_help();
        return;
    }

    let result = match args[1].as_str() {
        "new" => cmd_new(&args[2..]),
        "check" => cmd_check(&args[2..]),
        "run" => cmd_run(&args[2..]),
        "build" => cmd_build(&args[2..]),
        "version" | "--version" | "-v" => {
            println!("pkp {}", VERSION);
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => {
            // Convenience: allow `pkp file.pkp` to run directly!
            if other.ends_with(".pkp") {
                cmd_run(&args[1..])
            } else {
                Err(format!("Unknown command '{}'. Run `pkp help` for usage.", other))
            }
        }
    };

    if let Err(err) = result {
        eprintln!("{}", err);
        process::exit(1);
    }
}

fn print_help() {
    println!(
        r#"PKP v{VERSION} — An easy, C#-inspired machine-level language for every platform.

USAGE:
  pkp new <name>                       Create a starter cross-platform PKP project
  pkp check <file.pkp>                 Type-check and validate a PKP file
  pkp run <file.pkp> [--wasm]          Compile to native machine code (or WASM) and run
  pkp build <file.pkp> [OPTIONS]       Build for one or all platforms

BUILD OPTIONS:
  --target <t>   native | desktop | web | wasm | ios | android | c | all (default: all)
  -o <dir>       Output directory (default: ./dist)
  --debug        Build unoptimized native binary with debug symbols (-O0 -g)

EXAMPLES:
  pkp run examples/hello.pkp
  pkp run examples/hello.pkp --wasm
  pkp build examples/counter_app.pkp --target all -o dist
  pkp build examples/systems.pkp --target desktop
  pkp build examples/counter_app.pkp --target web
"#
    );
}

fn load_program_recursive(path: &Path, visited: &mut HashSet<PathBuf>) -> Result<(Program, String, String), String> {
    let canon = path
        .canonicalize()
        .map_err(|e| format!("Cannot open '{}': {}", path.display(), e))?;
    if !visited.insert(canon.clone()) {
        return Ok((
            Program {
                usings: Vec::new(),
                items: Vec::new(),
            },
            String::new(),
            path.display().to_string(),
        ));
    }

    let source = fs::read_to_string(&canon)
        .map_err(|e| format!("Failed to read '{}': {}", canon.display(), e))?;
    let fname = path.display().to_string();

    let tokens = Lexer::new(&source)
        .tokenize()
        .map_err(|d| d.format_with_source(&fname, &source))?;
    let mut program = Parser::new(tokens)
        .parse_program()
        .map_err(|d| d.format_with_source(&fname, &source))?;

    // Resolve relative `using "file.pkp";` imports
    let base_dir = canon.parent().unwrap_or_else(|| Path::new("."));
    let mut imported_items = Vec::new();
    for u in &program.usings {
        if u.ends_with(".pkp") {
            let inc_path = base_dir.join(u);
            let (sub_prog, _, _) = load_program_recursive(&inc_path, visited)?;
            imported_items.extend(sub_prog.items);
        }
    }
    if !imported_items.is_empty() {
        imported_items.extend(program.items);
        program.items = imported_items;
    }

    Ok((program, source, fname))
}

fn compile_checked(path: &Path) -> Result<CheckedProgram, String> {
    let mut visited = HashSet::new();
    let (program, source, fname) = load_program_recursive(path, &mut visited)?;
    Checker::new()
        .check(program)
        .map_err(|d| d.format_with_source(&fname, &source))
}

fn cmd_new(args: &[String]) -> Result<(), String> {
    let name = args
        .first()
        .ok_or_else(|| "Usage: pkp new <project-name>".to_string())?;
    let dir = Path::new(name);
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let main_file = dir.join("main.pkp");
    let template = format!(
        r#"// {name}.pkp — Built once, runs on Web, Desktop, iOS & Android
var count = 0;

void Increment() {{
    count++;
    Render();
}}

void Reset() {{
    count = 0;
    Render();
}}

void Render() {{
    UI.Title("{name}");
    UI.Text("One easy C#-style language compiled to native machine code & WebAssembly.");
    UI.Stat("Counter", $"{{count}}");
    UI.BeginRow();
    UI.Button("Reset", Reset);
    UI.Button("+1", Increment);
    UI.EndRow();
}}

UI.Theme("dark");
UI.Start(Render);
"#
    );
    fs::write(&main_file, template).map_err(|e| e.to_string())?;
    println!("Created {}/main.pkp", name);
    println!("Next steps:");
    println!("  pkp run {}/main.pkp", name);
    println!("  pkp build {}/main.pkp --target all -o {}/dist", name, name);
    Ok(())
}

fn cmd_check(args: &[String]) -> Result<(), String> {
    let file = args
        .first()
        .ok_or_else(|| "Usage: pkp check <file.pkp>".to_string())?;
    let checked = compile_checked(Path::new(file))?;
    println!(
        "OK: {} ({} structs, {} enums, {} functions, {} globals{})",
        file,
        checked.structs.len(),
        checked.enums.len(),
        checked.funcs.len(),
        checked.globals.len(),
        if checked.uses_ui { ", UI enabled" } else { "" }
    );
    Ok(())
}

fn cmd_run(args: &[String]) -> Result<(), String> {
    let mut file: Option<&str> = None;
    let mut use_wasm = false;
    let mut debug = false;

    for a in args {
        match a.as_str() {
            "--wasm" | "--web" => use_wasm = true,
            "--debug" => debug = true,
            s if s.starts_with('-') => return Err(format!("Unknown flag '{}'", s)),
            s => file = Some(s),
        }
    }

    let file = file.ok_or_else(|| "Usage: pkp run <file.pkp> [--wasm]".to_string())?;
    let path = Path::new(file);
    let app_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("pkp_app");

    let checked = compile_checked(path)?;
    let tmp_dir = env::temp_dir().join(format!("pkp_run_{}_{}", app_name, process::id()));
    fs::create_dir_all(&tmp_dir).map_err(|e| e.to_string())?;

    if use_wasm {
        let (wasm_path, _) = targets::emit_web_target(&checked, &tmp_dir, app_name)?;
        let runner = format!(
            r#"const fs = require("fs");
const {{ createPkpRuntime }} = require({:?});
(async () => {{
  const bytes = fs.readFileSync({:?});
  const rt = createPkpRuntime({{
    onPrint: (t, nl) => process.stdout.write(nl ? t + "\n" : t),
    onClear: () => {{}}
  }});
  const {{ instance }} = await WebAssembly.instantiate(bytes, {{ env: rt.env }});
  const api = rt.bind(instance);
  api.exports.pkp_main();
}})().catch(e => {{ console.error(e); process.exit(1); }});
"#,
            tmp_dir.join("pkp_web.js").display().to_string(),
            wasm_path.display().to_string()
        );
        let runner_path = tmp_dir.join("run.js");
        fs::write(&runner_path, runner).map_err(|e| e.to_string())?;
        let status = Command::new("node")
            .arg(&runner_path)
            .status()
            .map_err(|e| format!("Failed to run node for --wasm: {}", e))?;
        let _ = fs::remove_dir_all(&tmp_dir);
        if !status.success() {
            return Err("WebAssembly execution failed".to_string());
        }
        return Ok(());
    }

    let c_out = generate_c(&checked);
    let bin = targets::compile_native_binary(&c_out, &tmp_dir, app_name, debug)?;
    let status = Command::new(&bin)
        .status()
        .map_err(|e| format!("Failed to run native binary: {}", e))?;
    let _ = fs::remove_dir_all(&tmp_dir);
    if !status.success() {
        return Err(format!("Program exited with status {:?}", status.code()));
    }
    Ok(())
}

fn cmd_build(args: &[String]) -> Result<(), String> {
    let mut file: Option<&str> = None;
    let mut target = "all".to_string();
    let mut out_dir = PathBuf::from("dist");
    let mut debug = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--target" | "-t" => {
                i += 1;
                target = args
                    .get(i)
                    .ok_or_else(|| "Expected value after --target".to_string())?
                    .to_lowercase();
            }
            "-o" | "--out" => {
                i += 1;
                out_dir = PathBuf::from(
                    args.get(i)
                        .ok_or_else(|| "Expected directory after -o".to_string())?,
                );
            }
            "--debug" => debug = true,
            s if s.starts_with('-') => return Err(format!("Unknown option '{}'", s)),
            s => file = Some(s),
        }
        i += 1;
    }

    let file = file.ok_or_else(|| "Usage: pkp build <file.pkp> [--target all|desktop|web|wasm|ios|android|c] [-o dir]".to_string())?;
    let path = Path::new(file);
    let app_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("pkp_app")
        .replace('-', "_");

    let checked = compile_checked(path)?;
    let c_out = generate_c(&checked);

    match target.as_str() {
        "native" | "desktop" => {
            let bin = targets::emit_desktop_target(&c_out, &out_dir.join("desktop"), &app_name, debug)?;
            println!("Built Desktop native binary -> {}", bin.display());
        }
        "web" => {
            let (wasm, html) = targets::emit_web_target(&checked, &out_dir.join("web"), &app_name)?;
            println!("Built WebAssembly module   -> {}", wasm.display());
            println!("Built Web host bundle      -> {}", html.display());
        }
        "wasm" => {
            fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
            let wasm = generate_wasm(&checked);
            let wp = out_dir.join(format!("{}.wasm", app_name));
            fs::write(&wp, &wasm).map_err(|e| e.to_string())?;
            println!("Built WebAssembly binary   -> {} ({} bytes)", wp.display(), wasm.len());
        }
        "ios" => {
            targets::emit_ios_target(&c_out, &out_dir.join("ios"), &app_name)?;
            println!("Built iOS SwiftUI + C ABI  -> {}/ios/", out_dir.display());
        }
        "android" => {
            targets::emit_android_target(&c_out, &out_dir.join("android"), &app_name)?;
            println!("Built Android Compose+JNI  -> {}/android/", out_dir.display());
        }
        "c" => {
            targets::emit_c_target(&c_out, &out_dir.join("c"))?;
            println!("Built portable C11 + ABI   -> {}/c/", out_dir.display());
        }
        "all" => {
            targets::emit_c_target(&c_out, &out_dir.join("c"))?;
            let bin = targets::emit_desktop_target(&c_out, &out_dir.join("desktop"), &app_name, debug)?;
            let (wasm, html) = targets::emit_web_target(&checked, &out_dir.join("web"), &app_name)?;
            targets::emit_ios_target(&c_out, &out_dir.join("ios"), &app_name)?;
            targets::emit_android_target(&c_out, &out_dir.join("android"), &app_name)?;
            println!("PKP built '{}' for ALL platforms:", file);
            println!("  [C/ABI]   {}/c/app.c + pkp_app.h", out_dir.display());
            println!("  [Desktop] {} (native machine code)", bin.display());
            println!("  [Web]     {} + {}", wasm.display(), html.display());
            println!("  [iOS]     {}/ios/ (SwiftUI + libpkpapp build script)", out_dir.display());
            println!("  [Android] {}/android/ (Jetpack Compose + JNI/NDK)", out_dir.display());
        }
        other => {
            return Err(format!(
                "Unknown target '{}'. Valid targets: native, desktop, web, wasm, ios, android, c, all",
                other
            ));
        }
    }

    Ok(())
}
