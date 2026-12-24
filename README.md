# PKP (`.pkp`)

**PKP** is an easy, C#-inspired, machine-level programming language designed around one promise: **write once in simple code, compile directly to every platform.**

- **Easy C#-style syntax** — top-level statements (no boilerplate `class Program` required), `var` inference, interpolated strings (`$"Hello {name}"`), expression-bodied functions (`int Add(int a, int b) => a + b;`), `struct` / `class` with methods, `enum`, `switch`, `foreach`, and **optional semicolons**.
- **True machine-level power** — compiles straight to **native machine code** (via portable C11 + `clang`/`gcc`) with zero VM overhead, direct `struct` layouts, raw pointers (`ptr<T>`, `&x`, `*p`), `Memory.Alloc`/`Free`/`ReadByte`/`WriteByte`, `sizeof(T)`, bitwise operators, and C `extern` FFI.
- **Zero-dependency binary WebAssembly backend** — emits valid `.wasm` bytecode directly from the PKP compiler (no `emcc`, `llvm`, or `wasm-ld` required!).
- **Every platform from one `.pkp` file** — Web (`.wasm` + HTML/JS host), Desktop (native binary + CMake), iOS (C ABI + SwiftUI host bridge), Android (NDK/JNI + Jetpack Compose host bridge), and embeddable C11 static/shared ABI.

---

## Quick Start

### 1. Build the `pkp` compiler

Requires Rust (`cargo`) and a C compiler (`clang` or `gcc`). `node` is optional for `pkp run --wasm`.

```bash
cargo build --release
./target/release/pkp help
```

### 2. Run an example natively (machine code) or in WebAssembly

```bash
./target/release/pkp run examples/hello.pkp
./target/release/pkp run examples/hello.pkp --wasm
```

### 3. Build one app for ALL platforms

```bash
./target/release/pkp build examples/counter_app.pkp --target all -o dist
```

This outputs:

| Folder | Artifact | Description |
| --- | --- | --- |
| `dist/web/` | `app.wasm`, `pkp_web.js`, `index.html` | Direct binary WebAssembly module + responsive DOM host (works via HTTP or offline) |
| `dist/desktop/` | `counter_app`, `app.c`, `pkp_app.h`, `CMakeLists.txt` | Compiled native executable + portable desktop build files |
| `dist/ios/` | `app.c`, `pkp_app.h`, `PkpBridge.swift`, `build_ios.sh` | SwiftUI host bridge + static `libpkpapp.a` build script for macOS/Xcode |
| `dist/android/` | `app/src/main/cpp/pkp_jni.c`, `MainActivity.kt`, Gradle/CMake | Native JNI C bridge + Jetpack Compose UI host for Android Studio / NDK |
| `dist/c/` | `app.c`, `pkp_app.h` | Embeddable C11 source + public ABI header for any language or MCU |

---

## Language Guide

### Hello World

```csharp
var name = "Pavan";
Console.WriteLine($"Hello, {name}! Welcome to PKP.");

int Add(int a, int b) => a + b;
Console.WriteLine($"2 + 3 = {Add(2, 3)}");
```

### Machine-Level Structs, Pointers & Memory

```csharp
struct Vec2 {
    public double X;
    public double Y;

    public double LengthSq() {
        return X * X + Y * Y;
    }
}

var v = new Vec2 { X = 3.0, Y = 4.0 };
Console.WriteLine($"len^2 = {v.LengthSq()}, sizeof = {sizeof(Vec2)} bytes");

int num = 42;
ptr<int> p = &num;
*p = 99;
Console.WriteLine($"num = {num}");

var buf = Memory.Alloc(4);
Memory.WriteByte(buf, 0, (byte)80);
Memory.Free(buf);
```

### Cross-Platform UI (`UI.*`)

The same `.pkp` UI code renders via DOM on WebAssembly, SwiftUI on iOS, Jetpack Compose on Android, and a terminal dashboard on headless Desktop binaries:

```csharp
var count = 0;

void Increment() { count++; Render(); }
void Reset() { count = 0; Render(); }

void Render() {
    UI.Title("PKP Counter");
    UI.Stat("Count", $"{count}");
    UI.BeginRow();
    UI.Button("Reset", Reset);
    UI.Button("+1", Increment);
    UI.EndRow();
}

UI.Theme("dark");
UI.Start(Render);
```

---

## CLI Commands

- `pkp new <name>` — scaffold a new cross-platform PKP project
- `pkp check <file.pkp>` — parse and type-check with source-line caret diagnostics
- `pkp run <file.pkp>` — compile to native machine code and run immediately
- `pkp run <file.pkp> --wasm` — compile directly to `.wasm` and execute via Node.js
- `pkp build <file.pkp> --target <all|desktop|native|web|wasm|ios|android|c> [-o dir] [--debug]`

---

## Notes on Platform Compilation

- **Linux / Desktop native binaries** and **WebAssembly (`.wasm`)** binaries compile and execute directly on Linux without extra toolchains.
- **iOS (`libpkpapp.a` + SwiftUI)** requires macOS with Xcode Command Line Tools (`./dist/ios/build_ios.sh`).
- **Android (`.so` + Jetpack Compose APK)** requires the Android SDK & NDK / Android Studio to compile `dist/android/`.
- **Windows / macOS Desktop binaries** can be compiled directly from `dist/desktop/` using `CMakeLists.txt` or `clang`/`gcc`.

---

## Architecture

```
.pkp source
  → Lexer (src/lexer.rs)
  → Parser (src/parser.rs)
  → Type Checker & Layout Engine (src/checker.rs)
  ├─→ C11 + ABI Backend (src/codegen_c.rs) → clang/gcc → Native Machine Code (Desktop / iOS / Android / C)
  └─→ Binary WASM Backend (src/codegen_wasm.rs) → app.wasm → Web (Browser / Node.js)
```

License: MIT
