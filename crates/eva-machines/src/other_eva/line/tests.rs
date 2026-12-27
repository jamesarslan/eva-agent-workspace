use super::*;
use std::sync::atomic::AtomicUsize;

/// The two sides in one process, over a socket of this computer.
fn both(answer: impl Fn(Value) -> Value + Send + Sync + 'static) -> (Line, std::thread::JoinHandle<std::io::Result<()>>) {
    both_while(|| true, answer)
}

fn both_while(
    may: impl Fn() -> bool + Send + Sync + 'static,
    answer: impl Fn(Value) -> Value + Send + Sync + 'static,
) -> (Line, std::thread::JoinHandle<std::io::Result<()>>) {
    let (pipe, there) = ends();
    let read = there.try_clone().unwrap();
    let there = std::thread::spawn(move || listen(read, there, may, answer));
    (Line::over(pipe, Duration::from_secs(5)).unwrap(), there)
}

fn ends() -> (Pipe, std::net::TcpStream) {
    let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let here = std::net::TcpStream::connect(door.local_addr().unwrap()).unwrap();
    let there = door.accept().unwrap().0;
    let (read, close) = (here.try_clone().unwrap(), here.try_clone().unwrap());
    let end = Box::new(move || drop(close.shutdown(std::net::Shutdown::Both)));
    (Pipe { write: Box::new(here), read: Box::new(read), end }, there)
}

const SOON: Duration = Duration::from_secs(5);

#[test]
fn a_slow_answer_does_not_hold_up_the_others() {
    let (open, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let (line, there) = both(move |ask| {
        if ask == "slow" {
            let _ = wait.lock().unwrap().recv();
        }
        json!({"to": ask})
    });
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| line.ask(&json!("slow"), SOON));
        for n in 0..20 {
            assert_eq!(line.ask(&json!(n), SOON), Ok(json!({"to": n})));
        }
        open.send(()).unwrap();
        assert_eq!(slow.join().unwrap(), Ok(json!({"to": "slow"})));
    });
    assert!(line.is_open());
    drop(line);
    assert!(there.join().unwrap().is_ok(), "the other side ends with it");
}

#[test]
fn only_a_few_are_worked_on_at_once() {
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (n, m) = (Arc::clone(&now), Arc::clone(&most));
    let (line, _there) = both(move |_| {
        m.fetch_max(n.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(10));
        n.fetch_sub(1, Ordering::SeqCst);
        json!({})
    });
    std::thread::scope(|scope| {
        for _ in 0..30 {
            scope.spawn(|| line.ask(&json!({}), SOON).unwrap());
        }
    });
    assert!((1..=AT_ONCE).contains(&most.load(Ordering::SeqCst)));
}

#[test]
fn who_waits_hears_at_once_that_the_connection_broke() {
    let (pipe, mut there) = ends();
    writeln!(there, "Welcome to this computer").unwrap();
    writeln!(there, "{}", hello()).unwrap();
    let line = Line::over(pipe, SOON).unwrap();
    std::thread::scope(|scope| {
        let asked = scope.spawn(|| line.ask(&json!({}), Duration::from_secs(60)));
        let _ = there.read(&mut [0; 64]).unwrap();
        there.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(asked.join().unwrap(), Err(Lost::NoAnswer), "it may have arrived");
    });
    assert!(!line.is_open());
    assert_eq!(line.ask(&json!({}), SOON), Err(Lost::NotSent));
}

#[test]
fn a_silent_connection_is_given_up() {
    let (pipe, mut there) = ends();
    writeln!(there, "{}", hello()).unwrap();
    let line = Line::over(pipe, SOON).unwrap();
    assert_eq!(line.ask(&json!({}), Duration::from_millis(50)), Err(Lost::NoAnswer));
    assert!(!line.is_open());
}

#[test]
fn something_else_than_an_eva_is_no_line() {
    let (pipe, mut there) = ends();
    writeln!(there, "eva: error: unexpected argument '--line' found").unwrap();
    drop(there);
    assert!(Line::over(pipe, SOON).is_none());
    let (pipe, mut there) = ends();
    writeln!(there, "{}\nnot an answer", hello()).unwrap();
    let line = Line::over(pipe, SOON).unwrap();
    assert!(line.ask(&json!({}), SOON).is_err());
}

#[test]
fn too_long_a_request_stays_here() {
    let (line, _there) = both(|ask| ask);
    assert_eq!(line.ask(&json!("x".repeat(MAX_COPY)), SOON), Err(Lost::NotSent));
    assert_eq!(line.ask(&json!("x"), SOON), Ok(json!("x")));
}

#[test]
fn a_sign_in_that_was_taken_away_ends_the_connection_and_what_was_found_stays_there() {
    let may = Arc::new(AtomicBool::new(true));
    let (now, set) = (Arc::clone(&may), Arc::clone(&may));
    let (line, _there) = both_while(move || now.load(Ordering::SeqCst), move |ask| {
        if ask == "last" {
            set.store(false, Ordering::SeqCst);
        }
        json!({"to": ask})
    });
    assert_eq!(line.ask(&json!("first"), SOON), Ok(json!({"to": "first"})));
    assert_eq!(line.ask(&json!("last"), SOON), Err(Lost::NoAnswer), "it was done, and nobody hears more");
    assert!(!line.is_open());

    let (line, _there) = both_while(|| false, |_| panic!("nothing is done"));
    assert_eq!(line.ask(&json!("one"), SOON), Err(Lost::NotSent));
}

#[test]
fn whoever_waits_for_news_does_not_hold_up_a_message() {
    let (open, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let (line, _there) = both(move |ask| {
        if waits(&ask) {
            let _ = wait.lock().unwrap().recv();
        }
        ask
    });
    std::thread::scope(|scope| {
        for _ in 0..AT_ONCE + 2 {
            scope.spawn(|| line.ask(&json!({"wait": 25}), SOON));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(line.ask(&json!("message"), Duration::from_secs(2)), Ok(json!("message")));
        drop(open);
    });
}

#[test]
fn silence_is_noticed_and_a_slow_answer_is_no_silence() {
    let (quick, pong) = (Duration::from_millis(50), Duration::from_millis(400));
    let (line, _there) = both(|ask| {
        std::thread::sleep(Duration::from_millis(1000));
        ask
    });
    assert_eq!(line.ask_while(&json!("slow"), SOON, quick, pong), Ok(json!("slow")));

    let (pipe, mut there) = ends();
    writeln!(there, "{}", hello()).unwrap();
    let line = Line::over(pipe, SOON).unwrap();
    let begun = Instant::now();
    assert_eq!(line.ask_while(&json!({}), Duration::from_secs(60), quick, pong), Err(Lost::NoAnswer));
    assert!(begun.elapsed() < SOON, "nobody waits a minute for a computer that is gone");
}
