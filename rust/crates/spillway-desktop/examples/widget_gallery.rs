//! CHG-20261204-01 T5 L4:共用元件樣本截圖,給擁有者目視。以真實後端(winit)開啟 `WidgetGallery`,
//! 繪出後用 `Window::take_snapshot` 取得視窗自己的畫面(不受其他視窗遮蓋),存成 PNG 後結束。
//!
//! 用法(Windows 互動式工作階段):`widget_gallery.exe <輸出.png>`,預設 `artifacts/chg-20261204-01/widgets.png`。
//! PNG 以未壓縮的 deflate 區塊手寫,不新增相依(決策 12)。

use std::path::PathBuf;
use std::time::Duration;

use slint::ComponentHandle;
use spillway_desktop::WidgetGallery;

fn main() {
    let out = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("artifacts/chg-20261204-01/widgets.png"));
    let g = WidgetGallery::new().expect("建立元件樣本視窗");
    let w = g.as_weak();
    let target = out.clone();
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::SingleShot, Duration::from_millis(1200), move || {
        let Some(g) = w.upgrade() else { return };
        match g.window().take_snapshot() {
            Ok(buf) => {
                if let Some(dir) = target.parent() {
                    std::fs::create_dir_all(dir).ok();
                }
                let png = encode_png(buf.width(), buf.height(), buf.as_bytes());
                std::fs::write(&target, png).expect("寫入 PNG");
                println!("{} {}x{}", target.display(), buf.width(), buf.height());
            }
            Err(e) => eprintln!("截圖失敗:{e}"),
        }
        let _ = slint::quit_event_loop();
    });
    g.run().expect("事件迴圈");
    if !out.is_file() {
        std::process::exit(1);
    }
}

/// RGBA8 → PNG(filter 0、未壓縮 deflate)。
fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = w as usize * 4;
    let mut raw = Vec::with_capacity((stride + 1) * h as usize);
    for row in rgba.chunks(stride).take(h as usize) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    // zlib:CMF/FLG + 最多 65535 bytes 一個的 stored 區塊 + Adler-32
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        let len = b.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(b);
    }
    let (mut a, mut bb) = (1u32, 0u32);
    for &x in &raw {
        a = (a + u32::from(x)) % 65_521;
        bb = (bb + a) % 65_521;
    }
    z.extend_from_slice(&((bb << 16) | a).to_be_bytes());

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &z);
    chunk(&mut png, b"IEND", &[]);
    png
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = 0xFFFF_FFFFu32;
    for &b in kind.iter().chain(data) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
}
