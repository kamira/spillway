// CHG-20261201-02 T4:以 slint-build 編譯 ui/app.slint。
fn main() {
    slint_build::compile("ui/app.slint").expect("編譯 ui/app.slint 失敗");
}
