//! A renderer that panics ends its job with an error, and so do the jobs behind it: nobody waits for ever. One that
//! cannot be put away does not keep the program.
use kiln_mcp::backend::{BackendError, Between, FrameReq, NativeMode, RenderBackend, RenderFactory, StubRender};
use kiln_mcp::jobs::{render_worker, JobState, Jobs, NativeDone, NativeWork};
use kiln_mcp::{Config, Server};
use kiln_oracle::Image;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Duration;

struct Breaks;

impl RenderBackend for Breaks {
    fn backend(&self) -> String {
        "test".into()
    }
    fn engine(&self, _: NativeMode) -> String {
        "test".into()
    }
    fn sync(&mut self, _: &kiln_ir::Scene, _: &Path) -> Result<(), BackendError> {
        Ok(())
    }
    fn frame(&mut self, frame: i32, _: &FrameReq) -> Result<Image, BackendError> {
        panic!("no memory for picture {frame}")
    }
    fn video(
        &mut self,
        _: &[i32],
        _: f32,
        _: &dyn Fn(i32) -> FrameReq,
        _: &Path,
        _: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>,
        _: &mut Between,
    ) -> Result<(), BackendError> {
        unreachable!("stills only")
    }
}

impl Drop for Breaks {
    fn drop(&mut self) {
        panic!("it cannot be put away either")
    }
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kiln-mcp-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One picture for the render worker.
fn work(dir: &Path, job: Option<u32>, reply: Option<Sender<Result<NativeDone, BackendError>>>) -> NativeWork {
    NativeWork {
        scene: Arc::new(kiln_ir::Scene::new("s")),
        dir: dir.to_path_buf(),
        frames: vec![7],
        fps: 24.0,
        req: FrameReq::new(NativeMode::Pt, [8, 8], 1, kiln_ir::Denoise::Off),
        out: Some(dir.join("a.png")),
        video: false,
        keep_image: false,
        inline: false,
        stills: vec![],
        layers: None,
        job,
        reply,
        review: None,
        probe: None,
        tune: None,
    }
}

#[test]
fn a_renderer_that_panics_ends_its_job_and_those_behind_it() {
    let dir = folder("broken");
    let jobs = Arc::new(Jobs::default());
    let mut w = render_worker(Box::new(|| Ok(Box::new(Breaks) as _)), jobs.clone());
    let ids = [jobs.add("pt".into(), 1), jobs.add("pt".into(), 1)];
    for id in ids {
        w.send(work(&dir, Some(id), None));
    }
    let (tx, rx) = channel();
    w.send(work(&dir, None, Some(tx)));
    for j in jobs.wait(&ids, Duration::from_secs(10)) {
        let JobState::Failed(e) = &j.state else { panic!("job {}: {:?}", j.id, j.state) };
        assert_eq!(e.code, "E_CRASH");
        assert!(e.msg.contains("no memory for picture 7"), "{}", e.msg);
    }
    assert!(rx.recv_timeout(Duration::from_secs(10)).unwrap().is_err());
    drop(w);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A card that is full when the renderer is opened: this job fails, the next one draws. A panic while it is opened ends its job too.
#[test]
fn a_renderer_that_did_not_open_is_asked_for_again() {
    let dir = folder("full");
    let jobs = Arc::new(Jobs::default());
    let mut full = true;
    let open = move || match std::mem::take(&mut full) {
        true => Err(BackendError::new("E_GPU", "out of memory: 16 MB wanted, 3 MB of the card free", "")),
        false => Ok(Box::new(StubRender::default()) as Box<dyn RenderBackend>),
    };
    let draw = |w: &mut kiln_mcp::jobs::Lazy<NativeWork>| {
        let id = jobs.add("pt".into(), 1);
        w.send(work(&dir, Some(id), None));
        jobs.wait(&[id], Duration::from_secs(10)).pop().unwrap().state
    };
    let mut w = render_worker(Box::new(open), jobs.clone());
    let first = draw(&mut w);
    assert!(matches!(&first, JobState::Failed(e) if e.msg.contains("16 MB wanted")), "{first:?}");
    let second = draw(&mut w);
    assert!(matches!(second, JobState::Done(_)), "{second:?}");
    let mut w = render_worker(Box::new(|| panic!("no driver")), jobs.clone());
    let third = draw(&mut w);
    assert!(matches!(&third, JobState::Failed(e) if e.code == "E_CRASH" && e.msg.contains("no driver")), "{third:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A film that has failed by the time its call is answered: the answer says so, and `wait` does not say it again.
#[test]
fn a_film_that_failed_at_once_is_told_at_once() {
    let dir = folder("at-once");
    let render: RenderFactory = Box::new(|| Err(BackendError::new("E_GPU", "out of memory: 16 MB wanted", "")));
    let mut s = Server::new(Config { render, ..Config::stub(dir.clone(), 0) });
    assert!(!s.call("scene", &json!({"open": "r.kiln"})).1);
    assert!(!s.call("edit", &json!({"kiln": "mesh b cube size=0.4\nobj Arm mesh=b pos=0,0,1"})).1);
    let (t, _) = s.call("render", &json!({"mode": "pt", "frames": "0..23", "res": "64x36"}));
    assert!(t.starts_with("job 1 failed pt ") && t.contains("E_GPU: out of memory: 16 MB wanted"), "{t}");
    assert!(!t.contains("wait jobs="), "{t}");
    s.jobs.add("pt".into(), 1);
    let (t, _) = s.call("wait", &json!({"timeout": 0}));
    assert!(t.starts_with("job 2 queued "), "{t}");
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// NVIDIA's driver now and then does not come back when a scene is taken apart, nor from its exit handler.
#[test]
#[cfg(target_os = "linux")]
fn a_program_ends_with_a_renderer_that_never_comes_back() {
    use std::process::{Command, Stdio};
    use std::time::Instant;
    const NAME: &str = "a_program_ends_with_a_renderer_that_never_comes_back";
    extern "C" {
        fn atexit(f: extern "C" fn()) -> std::ffi::c_int;
    }
    extern "C" fn never() {
        std::thread::sleep(Duration::from_secs(600));
    }
    struct Stays;
    impl Drop for Stays {
        fn drop(&mut self) {
            never();
        }
    }
    if std::env::var_os("KILN_TEST_END").is_some() {
        // SAFETY: libc's `atexit` with a function that takes and gives nothing
        assert_eq!(unsafe { atexit(never) }, 0);
        print!("the last line");
        kiln_mcp::jobs::end(Stays, 3)
    }
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args([NAME, "--exact", "--nocapture"]).env("KILN_TEST_END", "1");
    let mut c = c.stdout(Stdio::piped()).spawn().unwrap();
    let t = Instant::now();
    while c.try_wait().unwrap().is_none() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = c.kill();
    let o = c.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(3), "after {:?}", t.elapsed());
    assert!(String::from_utf8_lossy(&o.stdout).ends_with("the last line"));
}
