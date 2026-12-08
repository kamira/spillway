//! CHG-20261207-07 T3 L2:對話框的執行緒與回呼(以替身取代 Win32 呼叫,不開真正的對話框)。

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::thread::{self, ThreadId};
use std::time::Duration;

use spillway_desktop::dialogs::{DialogError, DialogResult, Runner};

type Job = Box<dyn FnOnce() + Send>;

/// 本執行緒扮演 GUI 執行緒:回呼進佇列,由 `next` 取出執行。
struct Gui {
    runner: Runner,
    jobs: mpsc::Receiver<Job>,
    out: mpsc::Receiver<(DialogResult, ThreadId)>,
    tx: mpsc::Sender<(DialogResult, ThreadId)>,
}

impl Gui {
    fn new() -> Gui {
        let (jtx, jobs) = mpsc::channel::<Job>();
        let (tx, out) = mpsc::channel();
        Gui { runner: Runner::new(Arc::new(move |j| jtx.send(j).unwrap())), jobs, out, tx }
    }

    fn open(&self, dialog: impl FnOnce() -> io::Result<Option<PathBuf>> + Send + 'static) {
        let tx = self.tx.clone();
        self.runner.run(dialog, move |r| tx.send((r, thread::current().id())).unwrap());
    }

    fn next(&self) -> DialogResult {
        assert!(self.out.try_recv().is_err(), "結果只能由 GUI 執行緒送出");
        self.jobs.recv_timeout(Duration::from_secs(10)).expect("沒有回呼")();
        let (r, id) = self.out.try_recv().expect("回呼沒有執行 done");
        assert_eq!(id, thread::current().id());
        r
    }
}

#[test]
fn result_comes_back_on_the_gui_thread_and_dialog_runs_elsewhere() {
    let g = Gui::new();
    let gui = thread::current().id();
    let p = PathBuf::from(r"C:\匯出 資料\帳本 12 月.csv");
    let want = p.clone();
    g.open(move || {
        assert_ne!(thread::current().id(), gui);
        Ok(Some(p))
    });
    assert_eq!(g.next(), Ok(Some(want)));
}

#[test]
fn cancel_is_not_an_error_and_failures_carry_the_reason() {
    let g = Gui::new();
    g.open(|| Ok(None));
    assert_eq!(g.next(), Ok(None));
    g.open(|| Err(io::Error::other("選取的路徑過長")));
    assert_eq!(g.next(), Err(DialogError::Failed("選取的路徑過長".into())));
}

#[test]
fn second_dialog_is_refused_while_one_is_open() {
    let g = Gui::new();
    let (close, wait) = mpsc::channel::<()>();
    g.open(move || {
        wait.recv().unwrap();
        Ok(Some("first".into()))
    });
    g.open(|| panic!("不得開第二個"));
    assert_eq!(g.next(), Err(DialogError::Busy));
    close.send(()).unwrap();
    assert_eq!(g.next(), Ok(Some("first".into())));
    g.open(|| Ok(Some("second".into())));
    assert_eq!(g.next(), Ok(Some("second".into())));
}

#[test]
fn panic_in_the_dialog_thread_is_reported_and_does_not_block_later_dialogs() {
    let g = Gui::new();
    g.open(|| panic!("測試用 panic"));
    assert!(matches!(g.next(), Err(DialogError::Failed(_))));
    g.open(|| Ok(None));
    assert_eq!(g.next(), Ok(None));
}
