use fotella_print::spool::windows::{
    outstanding_submits, submit, BandSource, Gdi, RasterJob, RasterPage,
};
use fotella_print::spool::{SpoolAttempt, SpoolLookup};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<String>>,
    fail: Mutex<Option<&'static str>>,
    gate: (Mutex<bool>, Condvar),
}
impl Fake {
    fn call(&self, name: &'static str) -> Result<(), String> {
        self.calls.lock().unwrap().push(name.into());
        if *self.fail.lock().unwrap() == Some(name) {
            Err(name.into())
        } else {
            Ok(())
        }
    }
}
impl Gdi for Fake {
    type Dc = ();
    fn create(&self, _: &str) -> Result<(), String> {
        self.call("create")
    }
    fn start_doc(&self, _: &mut (), _: &str, _: Option<&str>) -> Result<u32, String> {
        self.call("start_doc")?;
        Ok(42)
    }
    fn start_page(&self, _: &mut ()) -> Result<(), String> {
        self.call("start_page")
    }
    fn band(&self, _: &mut (), _: u32, _: u32, _: u32, _: u32, dib: &[u8]) -> Result<(), String> {
        assert_eq!(dib, &[3, 2, 1, 0]);
        self.call("band")?;
        let mut open = self.gate.0.lock().unwrap();
        while !*open {
            open = self.gate.1.wait(open).unwrap();
        }
        Ok(())
    }
    fn end_page(&self, _: &mut ()) -> Result<(), String> {
        self.call("end_page")
    }
    fn end_doc(&self, _: &mut ()) -> Result<(), String> {
        self.call("end_doc")
    }
    fn abort(&self, _: &mut ()) {
        let _ = self.call("abort");
    }
    fn delete(&self, _: ()) {
        let _ = self.call("delete");
    }
    fn lookup(&self, _: &str, _: &str) -> SpoolLookup {
        SpoolLookup::NotFound
    }
}
struct Source {
    api: Arc<Fake>,
    pages: u32,
}
impl BandSource for Source {
    fn next_page(&mut self) -> Result<Option<RasterPage>, String> {
        self.api.call("next_page")?;
        if self.pages == 0 {
            Ok(None)
        } else {
            self.pages -= 1;
            Ok(Some(RasterPage {
                width: 1,
                height: 1,
            }))
        }
    }
    fn next_band(&mut self, _: u32) -> Result<Vec<u8>, String> {
        self.api.call("source")?;
        Ok(vec![1, 2, 3])
    }
    fn finish(&mut self) -> Result<(), String> {
        if *self.api.fail.lock().unwrap() == Some("source_changed") {
            self.api.calls.lock().unwrap().push("finish".into());
            return Err("source_changed".into());
        }
        self.api.call("finish")
    }
}
fn job(api: Arc<Fake>) -> RasterJob {
    RasterJob {
        queue: "q".into(),
        nonce: "n".into(),
        output: None,
        band_rows: 1,
        source: Box::new(Source { api, pages: 2 }),
    }
}
fn release(api: &Fake) {
    *api.gate.0.lock().unwrap() = true;
    api.gate.1.notify_all();
}
#[test]
fn success_and_each_fault_cleanup() {
    for fail in [
        None,
        Some("create"),
        Some("start_doc"),
        Some("next_page"),
        Some("start_page"),
        Some("source"),
        Some("band"),
        Some("end_page"),
        Some("finish"),
        Some("end_doc"),
    ] {
        let api = Arc::new(Fake::default());
        *api.fail.lock().unwrap() = fail;
        release(&api);
        let result = submit(api.clone(), job(api.clone()), Duration::from_secs(2));
        assert_eq!(
            matches!(result, SpoolAttempt::Acknowledged(_)),
            fail.is_none(),
            "{fail:?}"
        );
        let calls = api.calls.lock().unwrap();
        assert_eq!(
            calls.iter().filter(|v| *v == "delete").count(),
            usize::from(fail != Some("create")),
            "{fail:?}"
        );
        assert_eq!(
            calls.iter().filter(|v| *v == "abort").count(),
            usize::from(!matches!(fail, None | Some("create") | Some("start_doc"))),
            "{fail:?}"
        );
        if fail.is_none() {
            assert_eq!(calls.iter().filter(|v| *v == "start_page").count(), 2);
            assert_eq!(calls.iter().filter(|v| *v == "end_page").count(), 2);
            assert_eq!(calls.iter().filter(|v| *v == "finish").count(), 1);
            assert!(
                calls.iter().position(|v| v == "finish")
                    < calls.iter().position(|v| v == "end_doc")
            );
        }
    }
}
#[test]
fn source_change_aborts_before_end_doc() {
    let api = Arc::new(Fake::default());
    *api.fail.lock().unwrap() = Some("source_changed");
    release(&api);
    assert!(
        matches!(submit(api.clone(), job(api.clone()), Duration::from_secs(2)), SpoolAttempt::Refused { reason } if reason == "source_changed")
    );
    let calls = api.calls.lock().unwrap();
    assert_eq!(calls.iter().filter(|v| *v == "end_page").count(), 2);
    assert!(!calls.contains(&"end_doc".into()));
    assert_eq!(calls.iter().filter(|v| *v == "abort").count(), 1);
    assert_eq!(calls.iter().filter(|v| *v == "delete").count(), 1);
}
#[test]
fn timeout_keeps_worker_alive() {
    let api = Arc::new(Fake::default());
    assert!(matches!(
        submit(api.clone(), job(api.clone()), Duration::from_millis(30)),
        SpoolAttempt::Unknown { .. }
    ));
    assert!(!api.calls.lock().unwrap().contains(&"delete".into()));
    release(&api);
    for _ in 0..100 {
        if api.calls.lock().unwrap().contains(&"delete".into()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("worker did not finish");
}

/// WI-07. The GDI calls cannot be killed, so a submit past its deadline is
/// unknown, its thread is counted until it returns, and a second submit to
/// the same queue on the same `Gdi` is refused meanwhile. Runs on every OS:
/// `Gdi` is faked.
#[test]
fn windows_deadline_refuses_resubmit_while_outstanding() {
    let api = Arc::new(Fake::default());
    let queue = "q".to_owned();
    let make = |api: &Arc<Fake>| RasterJob {
        queue: queue.clone(),
        nonce: "n".into(),
        output: None,
        band_rows: 1,
        source: Box::new(Source {
            api: api.clone(),
            pages: 2,
        }),
    };
    let first = submit(api.clone(), make(&api), Duration::from_millis(30));
    match first {
        SpoolAttempt::Unknown { reason } => assert!(reason.contains("look it up"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(outstanding_submits(&api, &queue), 1);
    let second = submit(api.clone(), make(&api), Duration::from_secs(2));
    assert!(
        matches!(second, SpoolAttempt::Refused { ref reason } if reason.contains("has not finished")),
        "{second:?}"
    );
    assert_eq!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| *c == "create")
            .count(),
        1,
        "the refused submit made no GDI call"
    );
    release(&api);
    for _ in 0..400 {
        if outstanding_submits(&api, &queue) == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        outstanding_submits(&api, &queue),
        0,
        "the thread is reaped on return"
    );
    let third = submit(api.clone(), make(&api), Duration::from_secs(2));
    assert!(matches!(third, SpoolAttempt::Acknowledged(_)), "{third:?}");
    assert_eq!(outstanding_submits(&api, &queue), 0);
}

#[cfg(windows)]
#[test]
#[ignore = "requires an explicitly configured Windows print queue"]
fn live_windows_gdi() {
    use fotella_print::spool::windows::SystemGdi;
    use std::io::Read;
    struct Trace(SystemGdi);
    impl Gdi for Trace {
        type Dc = <SystemGdi as Gdi>::Dc;
        fn create(&self, q: &str) -> Result<Self::Dc, String> {
            let r = self.0.create(q);
            println!("API CreateDCW={}", r.is_ok());
            r
        }
        fn start_doc(&self, d: &mut Self::Dc, n: &str, o: Option<&str>) -> Result<u32, String> {
            let r = self.0.start_doc(d, n, o);
            println!("API StartDocW={r:?}");
            r
        }
        fn start_page(&self, d: &mut Self::Dc) -> Result<(), String> {
            let r = self.0.start_page(d);
            println!("API StartPage={r:?}");
            r
        }
        fn band(
            &self,
            d: &mut Self::Dc,
            w: u32,
            h: u32,
            y: u32,
            rows: u32,
            bytes: &[u8],
        ) -> Result<(), String> {
            let r = self.0.band(d, w, h, y, rows, bytes);
            println!("API StretchDIBits y={y} rows={rows} result={r:?}");
            r
        }
        fn end_page(&self, d: &mut Self::Dc) -> Result<(), String> {
            let r = self.0.end_page(d);
            println!("API EndPage={r:?}");
            r
        }
        fn end_doc(&self, d: &mut Self::Dc) -> Result<(), String> {
            let r = self.0.end_doc(d);
            println!("API EndDoc={r:?}");
            r
        }
        fn abort(&self, d: &mut Self::Dc) {
            self.0.abort(d);
            println!("API AbortDoc=called");
        }
        fn delete(&self, d: Self::Dc) {
            self.0.delete(d);
            println!("API DeleteDC=called");
        }
        fn lookup(&self, q: &str, n: &str) -> SpoolLookup {
            self.0.lookup(q, n)
        }
    }
    struct FileSource {
        file: std::fs::File,
        width: usize,
        height: u32,
        page_pending: bool,
    }
    impl BandSource for FileSource {
        fn next_page(&mut self) -> Result<Option<RasterPage>, String> {
            if std::mem::take(&mut self.page_pending) {
                Ok(Some(RasterPage {
                    width: self.width as u32,
                    height: self.height,
                }))
            } else {
                Ok(None)
            }
        }
        fn next_band(&mut self, rows: u32) -> Result<Vec<u8>, String> {
            let mut data = vec![0; self.width * 3 * rows as usize];
            self.file.read_exact(&mut data).map_err(|e| e.to_string())?;
            Ok(data)
        }
        fn finish(&mut self) -> Result<(), String> {
            let mut b = [0];
            if self.file.read(&mut b).map_err(|e| e.to_string())? != 0 {
                return Err("fixture has trailing bytes".into());
            }
            println!("API source_finish=ok");
            Ok(())
        }
    }
    fn env(name: &str) -> String {
        std::env::var(name).unwrap_or_else(|_| panic!("missing {name}"))
    }
    let width: u32 = env("FOTELLA_WIN_WIDTH").parse().unwrap();
    let height: u32 = env("FOTELLA_WIN_HEIGHT").parse().unwrap();
    let rows: u32 = env("FOTELLA_WIN_BAND_ROWS").parse().unwrap();
    let job = RasterJob {
        queue: env("FOTELLA_WIN_QUEUE"),
        nonce: env("FOTELLA_WIN_NONCE"),
        output: Some(env("FOTELLA_WIN_OUTPUT")),
        band_rows: rows,
        source: Box::new(FileSource {
            file: std::fs::File::open(env("FOTELLA_WIN_RGB")).unwrap(),
            width: width as usize,
            height,
            page_pending: true,
        }),
    };
    let result = submit(Arc::new(Trace(SystemGdi)), job, Duration::from_secs(120));
    println!("RECEIPT {result:?}");
    assert!(matches!(result, SpoolAttempt::Acknowledged(_)));
}
