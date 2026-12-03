// CHG-20261201-02 T12/T14:以 slint-build 編譯 ui/main.slint;Windows 目標另嵌入圖示、應用程式資訊清單與版本資訊
// (res/spillway-desktop.rc,決策 15)。
//
// 嵌入資源直接呼叫 mingw 的 windres(擁有者安裝的 mingw-w64,建置目標定案為 WSL 交叉建置 gnu),不經 embed-resource:
// build script 在建置主機(Linux)上編譯,`[target.'cfg(windows)'.build-dependencies]` 以主機判斷,交叉建置時拿不到
// embed-resource;改成無條件相依會讓它與其相依的 build script 首次在擁有者機器上執行(決策 12 要先過目),故不採用(施工偏差 X10)。
// msvc 目標本筆不支援嵌入資源(印出警告,執行檔照常產生)。
//
// debug 建置(含 cargo test)嵌入 Slint 除錯資訊,讓 i-slint-backend-testing 依無障礙名稱找元件;release 不嵌入。
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let debug = std::env::var("PROFILE").is_ok_and(|p| p == "debug");
    let config = slint_build::CompilerConfiguration::new().with_debug_info(debug);
    slint_build::compile_with_config("ui/main.slint", config).expect("編譯 ui/main.slint 失敗");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources();
    }
}

fn windows_resources() {
    for f in ["res/spillway-desktop.rc", "res/spillway-desktop.manifest", "res/spillway.ico"] {
        println!("cargo:rerun-if-changed={f}");
    }
    println!("cargo:rerun-if-env-changed=WINDRES");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.ends_with("-gnu") {
        println!("cargo:warning=非 gnu 的 Windows 目標({target}):本筆不嵌入圖示與資訊清單");
        return;
    }
    let arch = target.split('-').next().unwrap_or("x86_64");
    let windres = std::env::var("WINDRES").unwrap_or_else(|_| format!("{arch}-w64-mingw32-windres"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("spillway-desktop-res.o");
    let status = Command::new(&windres)
        .current_dir("res")
        .args(["--input-format=rc", "--output-format=coff", "-c", "65001", "-i", "spillway-desktop.rc", "-o"])
        .arg(&out)
        .status()
        .unwrap_or_else(|e| panic!("無法執行 {windres}({e});需要 mingw-w64 的 windres"));
    assert!(status.success(), "{windres} 編譯 res/spillway-desktop.rc 失敗");
    // 只連結到 bin(測試執行檔不需要)
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
