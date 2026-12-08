//! CHG-20261207-07 T3 L4:檔案對話框樣本,給擁有者操作。三個按鈕各開一種對話框,結果顯示在視窗並印到 stdout。
//! 只選路徑,不讀寫任何檔案。開啟期間計數器應持續增加(GUI 執行緒沒有被擋住)。
//!
//! 用法(Windows 互動式工作階段):`dialogs.exe [選資料夾的起始資料夾]`。

use std::path::PathBuf;
use std::time::Duration;

use slint::ComponentHandle;
use spillway_desktop::dialogs::{self, DialogResult, Filters};

slint::slint! {
    #[edition = "1.19"]
    import { Button } from "std-widgets.slint";
    export component Sample inherits Window {
        title: "檔案對話框樣本 — Spillway";
        preferred-width: 640px;
        preferred-height: 240px;
        default-font-family: "Microsoft JhengHei UI";
        in-out property <string> result: "尚未選擇";
        in-out property <int> ticks;
        callback save();
        callback open();
        callback folder();
        VerticalLayout {
            padding: 16px;
            spacing: 12px;
            HorizontalLayout {
                spacing: 8px;
                alignment: start;
                Button { text: "另存新檔"; clicked => { root.save(); } }
                Button { text: "開啟舊檔"; clicked => { root.open(); } }
                Button { text: "選資料夾"; clicked => { root.folder(); } }
            }
            Text { text: root.result; wrap: word-wrap; }
            Text { text: "計數器:" + root.ticks; }
        }
    }
}

const FILTERS: Filters = &[("CSV 檔案 (*.csv)", "*.csv"), ("所有檔案 (*.*)", "*.*")];

fn main() {
    let initial = std::env::args().nth(1).map(PathBuf::from);
    let ui = Sample::new().expect("建立視窗");
    let w = ui.as_weak();
    let show = move |what: &'static str| {
        let w = w.clone();
        move |r: DialogResult| {
            let text = match r {
                Ok(Some(p)) => format!("{what}:{}", p.display()),
                Ok(None) => format!("{what}:已取消"),
                Err(e) => format!("{what}:錯誤:{e}"),
            };
            println!("{text}");
            if let Some(ui) = w.upgrade() {
                ui.set_result(text.into());
            }
        }
    };
    let s = show.clone();
    ui.on_save(move || dialogs::save_file("匯出帳本", "帳本 2026-12.csv", FILTERS, s("另存新檔")));
    let s = show.clone();
    ui.on_open(move || dialogs::open_file("選擇檔案", FILTERS, s("開啟舊檔")));
    ui.on_folder(move || dialogs::pick_folder("選擇專案資料夾", initial.as_deref(), show("選資料夾")));
    let w = ui.as_weak();
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(250), move || {
        if let Some(ui) = w.upgrade() {
            ui.set_ticks(ui.get_ticks() + 1);
        }
    });
    ui.run().expect("事件迴圈");
}
