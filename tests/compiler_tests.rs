use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn pkp_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_pkp"))
}

fn run_example(name: &str, wasm: bool) -> String {
    let mut cmd = Command::new(pkp_bin());
    cmd.arg("run").arg(format!("examples/{}.pkp", name));
    if wasm {
        cmd.arg("--wasm");
    }
    let out = cmd.output().expect("failed to execute pkp");
    assert!(
        out.status.success(),
        "pkp run {} (wasm={}) failed:\nstderr: {}",
        name,
        wasm,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn hello_native_and_wasm_parity() {
    let native = run_example("hello", false);
    let wasm = run_example("hello", true);
    assert_eq!(native, wasm);
    assert!(native.contains("Hello, Developer! Welcome to PKP."));
    assert!(native.contains("2 + 3 = 5"));
    assert!(native.contains("sqrt(144) = 12"));
}

#[test]
fn systems_native_and_wasm_parity() {
    let native = run_example("systems", false);
    let wasm = run_example("systems", true);
    assert_eq!(native, wasm);
    assert!(native.contains("Pointer write verified: number = 1337"));
    assert!(native.contains("Heap bytes: 80, 75, 80, 33"));
    assert!(native.contains("Scaled Vec2(6, 8) len^2 = 100"));
}

#[test]
fn language_tour_native_and_wasm_parity() {
    let native = run_example("language_tour", false);
    let wasm = run_example("language_tour", true);
    assert_eq!(native, wasm);
    assert!(native.contains("Array count = 5, sum = 150"));
    assert!(native.contains("Loop total = 25"));
    assert!(native.contains("Fib(10) = 55"));
    assert!(native.contains("Language confirmed: PKP (len=3)"));
}

#[test]
fn optional_semicolons_and_class_program_main() {
    let tmp = std::env::temp_dir().join("pkp_test_optional_semi.pkp");
    fs::write(
        &tmp,
        r#"
using System
class Program {
    static void Main() {
        var greeting = "Easy C#"
        int Double(int x) => x * 2
        Console.WriteLine($"{greeting}: {Double(21)}")
    }
}
"#,
    )
    .unwrap();
    // Wait: top-level nested function inside class method isn't C#; test class Program.Main with top-level helper
    fs::write(
        &tmp,
        r#"
using System
int Double(int x) => x * 2

class Program {
    public static void Main() {
        var greeting = "Easy C#"
        Console.WriteLine($"{greeting}: {Double(21)}")
    }
}
"#,
    )
    .unwrap();
    let native = Command::new(pkp_bin())
        .args(["run", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let wasm = Command::new(pkp_bin())
        .args(["run", tmp.to_str().unwrap(), "--wasm"])
        .output()
        .unwrap();
    let _ = fs::remove_file(&tmp);
    assert!(native.status.success(), "{}", String::from_utf8_lossy(&native.stderr));
    assert!(wasm.status.success(), "{}", String::from_utf8_lossy(&wasm.stderr));
    let ns = String::from_utf8_lossy(&native.stdout);
    let ws = String::from_utf8_lossy(&wasm.stdout);
    assert_eq!(ns, ws);
    assert!(ns.contains("Easy C#: 42"));
}

#[test]
fn type_error_produces_friendly_diagnostic() {
    let tmp = std::env::temp_dir().join("pkp_test_bad.pkp");
    fs::write(&tmp, "int count = \"hello\";\n").unwrap();
    let out = Command::new(pkp_bin())
        .args(["check", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&tmp);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("Cannot assign string to 'count' of type int"));
    assert!(stderr.contains("^"));
}
