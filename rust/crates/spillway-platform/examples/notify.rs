//! CHG-20261208-02 T3 L4:系統通知樣本,給擁有者確認。送出一則通知後等圖示移除,再結束。
//!
//! 用法(Windows 互動式工作階段):`notify.exe [標題] [內文]`。

fn main() {
    let mut args = std::env::args().skip(1);
    let title = args.next().unwrap_or_else(|| "額度偏低".into());
    let body = args.next().unwrap_or_else(|| "成員「claude-max」的每週額度剩餘 8%,12 月 10 日 09:00 重置。(這是樣本)".into());
    match spillway_platform::notify(&title, &body) {
        Ok(()) => println!("已送出。圖示會在通知消失後移除,最多 30 秒;32 秒後本程式結束。"),
        Err(e) => {
            println!("失敗:{e}");
            std::process::exit(1);
        }
    }
    std::thread::sleep(std::time::Duration::from_secs(32));
}
