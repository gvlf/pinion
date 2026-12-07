use std::{
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use super::*;

const PAYLOAD_LEN: usize = 512 * 1024;

#[test]
#[ignore = "requires aria2c on PATH or PINION_ARIA2"]
fn aria2_transfer_lifecycle() {
    let server = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let downloads = temp.path().join("my downloads");
    let executable = std::env::var_os("PINION_ARIA2").unwrap_or_else(|| OsString::from("aria2c"));
    let connect = || {
        let mut engine = Engine::open(Storage::open(&data).unwrap()).unwrap();
        engine.connect(&executable);
        engine.refresh();
        assert!(
            matches!(engine.connection, Connection::Ready(_)),
            "{:?}",
            engine.connection
        );
        engine
    };

    let mut engine = connect();
    engine
        .configure(Settings {
            download_dir: downloads.clone(),
            max_downloads: 1,
        })
        .unwrap();
    let (added, failed) = engine.add(
        vec![server.source("payload.bin"), server.source("retry.bin")],
        &downloads,
    );
    assert_eq!(
        added,
        2,
        "{:?}",
        failed
            .iter()
            .map(|error| &error.message)
            .collect::<Vec<_>>()
    );
    let partial = wait_for(&mut engine, |row| {
        row.name == "payload.bin" && row.status == Status::Active && row.completed > 0
    });
    wait_for(&mut engine, |row| {
        row.name == "retry.bin" && row.status == Status::Waiting
    });
    engine.control(Action::Pause, &partial.id).unwrap();
    wait_for(&mut engine, |row| {
        row.id == partial.id && row.status == Status::Paused
    });
    let failed = wait_for(&mut engine, |row| {
        row.name == "retry.bin" && row.status == Status::Error
    });

    engine.shutdown();
    drop(engine);
    let mut engine = connect();
    assert_eq!(engine.state.settings.max_downloads, 1);
    assert!(engine.state.settings.download_dir.ends_with("my downloads"));
    let restored = wait_for(&mut engine, |row| {
        row.id == partial.id && row.status == Status::Paused
    });
    assert!(restored.retryable);
    assert!(
        engine
            .state
            .history
            .iter()
            .any(|row| row.id == failed.id && row.status == Status::Error)
    );
    assert!(!engine.live.iter().any(|row| row.id == failed.id));

    server.release.store(true, Ordering::SeqCst);
    engine.control(Action::Resume, &restored.id).unwrap();
    let complete = wait_for(&mut engine, |row| {
        row.id == partial.id && row.status == Status::Complete
    });
    assert_eq!(complete.completed, PAYLOAD_LEN as u64);
    let retained = downloads.join("payload.bin");
    assert_eq!(fs::read(&retained).unwrap(), vec![b'P'; PAYLOAD_LEN]);

    server.fix_failure.store(true, Ordering::SeqCst);
    engine.control(Action::Retry, &failed.id).unwrap();
    let retried = wait_for(&mut engine, |row| {
        row.name == "retry.bin" && row.status == Status::Complete
    });
    assert_ne!(retried.id, failed.id);
    assert!(!engine.state.history.iter().any(|row| row.id == failed.id));

    engine.control(Action::Remove, &complete.id).unwrap();
    engine.shutdown();
    drop(engine);
    let mut engine = connect();
    assert!(!engine.state.history.iter().any(|row| row.id == complete.id));
    assert!(engine.state.history.iter().any(|row| row.id == retried.id));
    assert_eq!(fs::metadata(retained).unwrap().len(), PAYLOAD_LEN as u64);

    let torrent = temp.path().join("local.torrent");
    let announce = format!("http://{}/announce", server.address);
    let mut metadata = format!("d8:announce{}:{announce}4:infod6:lengthi5e4:name11:payload.txt12:piece lengthi16384e6:pieces20:", announce.len()).into_bytes();
    // SHA-1 of the single piece, which contains the bytes `hello`.
    metadata.extend_from_slice(&[
        0xaa, 0xf4, 0xc6, 0x1d, 0xdc, 0xc5, 0xe8, 0xa2, 0xda, 0xbe, 0xde, 0x0f, 0x3b, 0x48, 0x2c,
        0xd9, 0xae, 0xa9, 0x43, 0x4d,
    ]);
    metadata.extend_from_slice(b"7:privatei1eee");
    fs::write(&torrent, metadata).unwrap();
    assert_eq!(
        engine
            .add(vec![Source::torrent(torrent).unwrap()], &downloads)
            .0,
        1
    );
    let uploaded = wait_for(&mut engine, |row| {
        row.name == "payload.txt" && row.status == Status::Active
    });
    engine.control(Action::Pause, &uploaded.id).unwrap();
    wait_for(&mut engine, |row| {
        row.id == uploaded.id && row.status == Status::Paused
    });
    engine.shutdown();
    drop(engine);
    let mut engine = connect();
    wait_for(&mut engine, |row| {
        row.id == uploaded.id && row.status == Status::Paused
    });
    engine.control(Action::Remove, &uploaded.id).unwrap();
    engine.shutdown();
}

fn wait_for(engine: &mut Engine, matches: impl Fn(&Transfer) -> bool) -> Transfer {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        engine.refresh();
        if let Some(row) = engine
            .live
            .iter()
            .chain(&engine.state.history)
            .find(|row| matches(row))
        {
            return row.clone();
        }
        assert!(
            Instant::now() < deadline,
            "Timed out with {:?}",
            engine.snapshot()
        );
        thread::sleep(Duration::from_millis(80));
    }
}

struct Fixture {
    address: SocketAddr,
    release: Arc<AtomicBool>,
    fix_failure: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    listener: Option<JoinHandle<()>>,
}

impl Fixture {
    fn new() -> Self {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = socket.local_addr().unwrap();
        let mut fixture = Self {
            address,
            release: Arc::new(AtomicBool::new(false)),
            fix_failure: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(false)),
            listener: None,
        };
        let (release, fix_failure, stop) = (
            fixture.release.clone(),
            fixture.fix_failure.clone(),
            fixture.stop.clone(),
        );
        fixture.listener = Some(thread::spawn(move || {
            for connection in socket.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let (release, fix_failure, stop) =
                    (release.clone(), fix_failure.clone(), stop.clone());
                if let Ok(stream) = connection {
                    thread::spawn(move || {
                        let _ = serve(stream, &release, &fix_failure, &stop);
                    });
                }
            }
        }));
        fixture
    }

    fn source(&self, name: &str) -> Source {
        Source::Url(format!("http://{}/{name}", self.address))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

fn serve(
    mut stream: TcpStream,
    release: &AtomicBool,
    fix_failure: &AtomicBool,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut request = BufReader::new(&stream).lines();
    let first = request.next().transpose()?.unwrap_or_default();
    let path = first.split_whitespace().nth(1).unwrap_or_default();
    let mut offset = None;
    for header in request {
        let header = header?.to_ascii_lowercase();
        if header.is_empty() {
            break;
        }
        if let Some(range) = header.strip_prefix("range: bytes=") {
            offset = range
                .split('-')
                .next()
                .and_then(|value| value.parse::<usize>().ok());
        }
    }
    if path.starts_with("/announce")
        || (path == "/retry.bin" && !fix_failure.load(Ordering::SeqCst))
    {
        return stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    }
    let start = offset.unwrap_or_default().min(PAYLOAD_LEN - 1);
    let length = PAYLOAD_LEN - start;
    if offset.is_some() {
        write!(
            stream,
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{PAYLOAD_LEN}\r\n",
            PAYLOAD_LEN - 1
        )?;
    } else {
        stream.write_all(b"HTTP/1.1 200 OK\r\n")?;
    }
    write!(
        stream,
        "Content-Length: {length}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n"
    )?;
    let prefix = length.min(128 * 1024);
    stream.write_all(&vec![b'P'; prefix])?;
    while path == "/payload.bin" && !release.load(Ordering::SeqCst) && !stop.load(Ordering::SeqCst)
    {
        thread::sleep(Duration::from_millis(40));
    }
    stream.write_all(&vec![b'P'; length - prefix])
}
