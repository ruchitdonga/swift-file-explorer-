//! Two ends on this machine, with the real protocol.
use super::*;

struct End {
    dir: PathBuf,
    r: Receiving,
    got: Receiver<Arc<Transfer>>,
}

fn end(tag: &str, auto: bool) -> End {
    let dir = crate::fs::paths::test_dir(&format!("nearby-{tag}"));
    std::fs::create_dir_all(dir.join("in")).unwrap();
    let c = Config {
        name: "Receiver".into(),
        folder: dir.join("in"),
        auto,
    };
    let (tx, got) = channel();
    let tx = Mutex::new(tx);
    let r = Receiving::start(
        0,
        c,
        move |t| {
            let _ = tx.lock().unwrap().send(t);
        },
        || {},
    )
    .unwrap();
    End { dir, r, got }
}

impl End {
    fn send(&self, paths: Vec<PathBuf>) -> Arc<Transfer> {
        let a = SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, self.r.addr.port());
        super::send(a, "?", "Sender".into(), paths, || {})
    }
    fn next(&self) -> Arc<Transfer> {
        self.got.recv_timeout(Duration::from_secs(10)).unwrap()
    }
}

fn until(t: &Transfer, what: &str, f: impl Fn(&View) -> bool) -> View {
    let s = Instant::now();
    loop {
        let v = t.view();
        if f(&v) {
            return v;
        }
        assert!(s.elapsed() < Duration::from_secs(20), "{what}: {v:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

const YES: Answer = Answer::Yes { remember: false };

#[test]
fn send_check_accept() {
    let e = end("full", false);
    let src = e.dir.join("src");
    std::fs::create_dir_all(src.join("Album/empty")).unwrap();
    let big: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(src.join("Album/big.bin"), &big).unwrap();
    std::fs::write(src.join("note.txt"), "hi").unwrap();
    std::fs::write(src.join("zero"), "").unwrap();
    std::fs::write(e.dir.join("in/note.txt"), "mine").unwrap();
    let s = e.send(vec![
        src.join("Album"),
        src.join("note.txt"),
        src.join("zero"),
    ]);
    let r = e.next();
    let sv = until(&s, "code", |v| v.stage == Stage::Check);
    let rv = until(&r, "code", |v| v.stage == Stage::Check);
    assert_eq!(sv.code, rv.code);
    assert_eq!((sv.peer.as_str(), rv.peer.as_str()), ("Receiver", "Sender"));
    // Nothing about the files before the sender has checked.
    std::thread::sleep(Duration::from_millis(100));
    assert!(r.view().names.is_empty());
    s.reply(YES);
    let v = until(&r, "offer", |v| v.stage == Stage::Asked);
    assert_eq!((v.tops, v.files, v.bytes), (3, 3, 3_000_002));
    assert_eq!(std::fs::read_dir(e.dir.join("in")).unwrap().count(), 1);
    r.reply(YES);
    let v = until(&r, "end", View::over);
    assert_eq!(v.stage, Stage::Done, "{v:?}");
    assert_eq!(until(&s, "end", View::over).stage, Stage::Done);
    assert_eq!(v.saved.len(), 3);
    let i = e.dir.join("in");
    assert_eq!(std::fs::read(i.join("Album/big.bin")).unwrap(), big);
    assert!(i.join("Album/empty").is_dir());
    assert_eq!(std::fs::read(i.join("note.txt")).unwrap(), b"mine");
    let new = v.saved.iter().find(|p| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("note"))
    });
    assert_eq!(std::fs::read(new.unwrap()).unwrap(), b"hi");
    assert_eq!(std::fs::read_dir(&i).unwrap().count(), 4, "no rest");
    let _ = std::fs::remove_dir_all(&e.dir);
}

#[test]
fn no_means_no() {
    let e = end("no", false);
    let f = e.dir.join("x");
    std::fs::write(&f, "x").unwrap();
    let s = e.send(vec![f.clone()]);
    let r = e.next();
    until(&s, "code", |v| v.stage == Stage::Check);
    // A second one meanwhile is told to wait.
    let two = e.send(vec![f.clone()]);
    until(&two, "busy", |v| v.stage == Stage::Check);
    two.reply(YES);
    let v = until(&two, "busy", View::over);
    assert!(
        matches!(&v.stage, Stage::Failed(e) if e.contains("Somebody else")),
        "{v:?}"
    );
    s.reply(YES);
    until(&r, "offer", |v| v.stage == Stage::Asked);
    r.reply(Answer::No);
    let v = until(&s, "no", View::over);
    assert_eq!(v.stage, Stage::Failed("They said no".into()));
    assert_eq!(std::fs::read_dir(e.dir.join("in")).unwrap().count(), 0);
    // Asking again at once isn't even answered.
    let s = e.send(vec![f]);
    assert!(matches!(
        until(&s, "ignored", View::over).stage,
        Stage::Failed(_)
    ));
    assert!(e.got.recv_timeout(Duration::from_millis(200)).is_err());
    let _ = std::fs::remove_dir_all(&e.dir);
}

#[test]
fn cancelled_in_the_middle() {
    for sender in [true, false] {
        let e = end(if sender { "cancel-s" } else { "cancel-r" }, false);
        let f = e.dir.join("large");
        // Sparse, and more than can be through before we stop it.
        std::fs::File::create(&f).unwrap().set_len(6 << 30).unwrap();
        let s = e.send(vec![f]);
        let r = e.next();
        until(&s, "code", |v| v.stage == Stage::Check);
        s.reply(YES);
        let v = until(&r, "offer", |v| v.stage == Stage::Asked || v.over());
        if v.over() {
            return; // no room for it on this machine
        }
        r.reply(YES);
        // A small disk refuses it.
        let v = until(&r, "moving", |v| v.done > 1_000_000 || v.over());
        if !v.over() {
            if sender { &s } else { &r }.cancel();
        }
        for t in [&s, &r] {
            let v = until(t, "stopped", View::over);
            assert!(matches!(v.stage, Stage::Failed(_)), "{v:?}");
        }
        let left = || std::fs::read_dir(e.dir.join("in")).unwrap().count();
        let t = Instant::now();
        while left() > 0 && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(left(), 0, "nothing half done stays");
        let _ = std::fs::remove_dir_all(&e.dir);
    }
}

/// Remembering: proofs work between two stores, and only between them.
#[test]
fn remembered() {
    let (a, b) = wire::tests::wires();
    let t = std::thread::spawn(move || Session::new(b, false).unwrap());
    let (mut a, mut b) = (Session::new(a, true).unwrap(), t.join().unwrap());
    let id = |c: &str| c.repeat(32);
    let known = |id: String, s: [u8; 32]| -> store::Store {
        let secret = store::hex(&crypto::protect(&s, false).unwrap());
        serde_json::from_value(serde_json::json!({
            "id": "", "known": [{ "id": id, "name": "n", "secret": secret }]
        }))
        .unwrap()
    };
    let mut check = |sa: [u8; 32], sb: Option<[u8; 32]>| {
        let mut one = known(id("b"), sa);
        one.id = id("a");
        let mut two = sb.map_or(store::Store::default(), |s| known(id("a"), s));
        two.id = id("b");
        std::thread::scope(|s| {
            let t = s.spawn(|| meet(&mut b, &two, "B").unwrap().trusted);
            let one = meet(&mut a, &one, "A").unwrap();
            assert_eq!(one.name, "B");
            (one.trusted, t.join().unwrap())
        })
    };
    assert_eq!(check([1; 32], Some([1; 32])), (true, true));
    assert_eq!(check([1; 32], Some([2; 32])), (false, false));
    assert_eq!(check([1; 32], None), (false, false));
}

#[test]
fn stops_listening() {
    let e = end("stop", false);
    let port = e.r.addr.port();
    drop(e.r);
    let t = Instant::now();
    while TcpListener::bind(("127.0.0.1", port)).is_err() {
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(&e.dir);
}

#[test]
fn only_the_local_network() {
    let a = "8.8.8.8:1".parse().unwrap();
    let t = send(a, "?", "x".into(), vec![std::env::temp_dir()], || {});
    assert!(
        matches!(&until(&t, "no", View::over).stage, Stage::Failed(e) if e.contains("own network"))
    );
}
