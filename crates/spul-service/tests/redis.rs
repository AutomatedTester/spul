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
