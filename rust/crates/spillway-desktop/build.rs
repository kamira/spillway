// CHG-20261201-02 T12:以 slint-build 編譯 ui/main.slint。
// debug 建置(含 cargo test)嵌入除錯資訊,讓 i-slint-backend-testing 依無障礙名稱找元件(等同 SLINT_EMIT_DEBUG_INFO=1);
// release 不嵌入。應用程式資訊清單與圖示(embed-resource)由 T14(可攜式 zip,決策 15)加入。
fn main() {
    let debug = std::env::var("PROFILE").is_ok_and(|p| p == "debug");
    let config = slint_build::CompilerConfiguration::new().with_debug_info(debug);
    slint_build::compile_with_config("ui/main.slint", config).expect("編譯 ui/main.slint 失敗");
}
