//! The Redis servers of a slice.

use std::time::{Duration, Instant};

use spul_service::Redis;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// A server, or `None` where the machine has no Redis and need not.
async fn server(name: &str) -> Option<Redis> {
    let why = match Redis::start(name).await {
        Ok(redis) => return Some(redis),
        Err(e) => e.to_string(),
    };
    let required = std::env::var("SPUL_REQUIRE_REDIS").as_deref() == Ok("1");
    assert!(why.contains("no Redis found") && !required, "{why}");
    eprintln!("skipped: {why}");
    None
}

fn address(redis: &Redis) -> String {
    let url = redis.url();
    url.strip_prefix("redis://").unwrap().to_owned()
}

/// What the server answers to `command`.
async fn ask(redis: &Redis, command: &str) -> String {
    let mut server = TcpStream::connect(address(redis)).await.unwrap();
    server
        .write_all(format!("{command}\r\n").as_bytes())
        .await
        .unwrap();
    let mut answer = vec![0; 4096];
    let n = server.read(&mut answer).await.unwrap();
    String::from_utf8_lossy(&answer[..n]).trim_end().to_owned()
}

#[tokio::test]
async fn each_server_starts_empty_and_is_gone_once_it_stops() {
    let (Some(jobs), Some(cache)) = tokio::join!(server("jobs"), server("cache")) else {
        return;
    };
    assert_ne!(jobs.url(), cache.url());
    assert_eq!(ask(&jobs, "SET order 7").await, "+OK");
    assert_eq!(ask(&jobs, "DBSIZE").await, ":1");
    assert_eq!(ask(&cache, "DBSIZE").await, ":0");
    // It writes nothing to disk, however much changes.
    assert!(ask(&jobs, "CONFIG GET save").await.ends_with("$0"));
    let (at, dir) = (address(&jobs), jobs.dir().to_owned());
    assert!(dir.is_dir());
    jobs.stop().await.unwrap();
    assert!(TcpStream::connect(at).await.is_err());
    assert!(!dir.exists());
    assert_eq!(ask(&cache, "PING").await, "+PONG");
    cache.stop().await.unwrap();
}

#[tokio::test]
async fn a_server_that_is_dropped_stops() {
    let Some(redis) = server("jobs").await else {
        return;
    };
    let at = address(&redis);
    drop(redis);
    let until = Instant::now() + Duration::from_secs(5);
    while TcpStream::connect(&at).await.is_ok() {
        assert!(Instant::now() < until, "it still answers");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_server_starts_from_what_another_was_left_with() {
    let Some(one) = server("jobs").await else {
        return;
    };
    // Bytes that are no text, as a session's store may keep.
    assert_eq!(
        ask(&one, r#"SET session "\xff\x00ada" PX 60000"#).await,
        "+OK"
    );
    assert_eq!(ask(&one, "SET soon 1 PX 1000").await, "+OK");
    assert_eq!(ask(&one, "SET gone 1 PX 1").await, "+OK");
    assert_eq!(ask(&one, "HSET cart tea 2").await, ":1");
    assert_eq!(
        ask(&one, "SELECT 3\r\nSET other 1 PX 50000\r\nDBSIZE").await,
        "+OK\r\n+OK\r\n:1"
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    let dir = one.dir().to_owned();
    let saved = one.keep().await.unwrap();

    // Each key has the time it had left, however long that was ago.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    for _ in 0..2 {
        let next = Redis::start_from("jobs", &saved).await.unwrap();
        assert_eq!(ask(&next, "GET soon").await, "$1\r\n1");
        assert_eq!(ask(&next, "DBSIZE").await, ":3");
        assert_eq!(ask(&next, "STRLEN session").await, ":5");
        assert_eq!(ask(&next, "HGET cart tea").await, "$1\r\n2");
        assert_eq!(ask(&next, "TTL cart").await, ":-1");
        for (ttl, most) in [("PTTL session", 60_000), ("SELECT 3\r\nPTTL other", 50_000)] {
            let left = ask(&next, ttl).await;
            let left: i64 = left.rsplit(':').next().unwrap().parse().unwrap();
            assert!((most - 1000..=most).contains(&left), "{ttl}: {left}");
        }
        assert_eq!(ask(&next, "DEL session").await, ":1");
        assert!(ask(&next, "CONFIG GET save").await.ends_with("$0"));
        next.stop().await.unwrap();
    }
    drop(saved);
    assert!(!dir.exists());
}
