use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::anyhow;

use super::*;

const TTL: Duration = Duration::from_mins(10);

/// A fetch that counts its runs (when awaited) and answers `text`.
#[expect(clippy::unused_async, reason = "get_or_fetch takes a future; it must count only when awaited")]
async fn fetch(runs: &AtomicUsize, text: &str) -> Result<String> {
    runs.fetch_add(1, Ordering::SeqCst);
    Ok(text.to_owned())
}

/// Decodes any text, as itself.
#[expect(clippy::unnecessary_wraps, reason = "get_or_fetch takes a decoder, which may fail")]
fn verbatim(text: &str) -> Result<String> {
    Ok(text.to_owned())
}

/// Makes every file of the cache `age` old.
fn age_files(name: &str, age: Duration) {
    let dir = root().unwrap().join(name);
    for entry in std::fs::read_dir(dir).unwrap() {
        let file = std::fs::File::options().write(true).open(entry.unwrap().path()).unwrap();
        file.set_modified(SystemTime::now().checked_sub(age).unwrap()).unwrap();
    }
}

// Origin: feature — disk cache TTL reuse and refetch, aac781a (exhaustive tests commit, no PR); data invented
#[tokio::test]
async fn fresh_answers_are_reused_stale_ones_fetched_again() {
    let cache = DiskCache::new("cache-test-ttl", TTL);
    let runs = AtomicUsize::new(0);
    assert_eq!(cache.get_or_fetch("key", fetch(&runs, "first"), verbatim).await.unwrap(), "first");
    assert_eq!(cache.get_or_fetch("key", fetch(&runs, "second"), verbatim).await.unwrap(), "first");
    assert_eq!(runs.load(Ordering::SeqCst), 1, "a fresh hit doesn't run the fetch");

    age_files("cache-test-ttl", Duration::from_secs(9 * 60 + 30));
    assert_eq!(
        cache.get_or_fetch("key", fetch(&runs, "second"), verbatim).await.unwrap(),
        "first",
        "just within the TTL"
    );

    age_files("cache-test-ttl", Duration::from_secs(10 * 60 + 1));
    assert_eq!(cache.get_or_fetch("key", fetch(&runs, "second"), verbatim).await.unwrap(), "second", "stale");
    assert_eq!(
        cache.get_or_fetch("key", fetch(&runs, "third"), verbatim).await.unwrap(),
        "second",
        "the refetch is stored"
    );
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

// Origin: feature — --fresh refreshing cache stores its answer for others, 1a0936f (PR #127); data invented
#[tokio::test]
async fn a_refreshing_cache_asks_again_and_stores_the_answer_for_others() {
    let runs = AtomicUsize::new(0);
    let cache = DiskCache::new("cache-test-refresh", TTL);
    assert_eq!(cache.get_or_fetch("key", fetch(&runs, "old"), verbatim).await.unwrap(), "old");
    let refreshing = DiskCache::new("cache-test-refresh", TTL).refreshing(true);
    assert_eq!(
        refreshing.get_or_fetch("key", fetch(&runs, "new"), verbatim).await.unwrap(),
        "new",
        "the fresh hit is ignored"
    );
    assert_eq!(
        cache.get_or_fetch("key", fetch(&runs, "newer"), verbatim).await.unwrap(),
        "new",
        "the new answer is stored"
    );
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

// Origin: feature — cache keys and directories kept apart, aac781a (exhaustive tests commit, no PR); data invented
#[tokio::test]
async fn keys_and_caches_are_kept_apart() {
    let runs = AtomicUsize::new(0);
    let cache = DiskCache::new("cache-test-keys", TTL);
    assert_eq!(cache.get_or_fetch("http://a/plan?x", fetch(&runs, "a"), verbatim).await.unwrap(), "a");
    assert_eq!(cache.get_or_fetch("http://b/plan?x", fetch(&runs, "b"), verbatim).await.unwrap(), "b");
    let other = DiskCache::new("cache-test-keys-other", TTL);
    assert_eq!(other.get_or_fetch("http://a/plan?x", fetch(&runs, "c"), verbatim).await.unwrap(), "c");
    assert_eq!(runs.load(Ordering::SeqCst), 3);

    // Another instance on the same directory (a later run) sees the stored answers.
    let again = DiskCache::new("cache-test-keys", TTL);
    assert_eq!(again.get_or_fetch("http://b/plan?x", fetch(&runs, "new"), verbatim).await.unwrap(), "b");
    assert_eq!(runs.load(Ordering::SeqCst), 3);
}

// Origin: feature — failed fetches are not cached, aac781a (exhaustive tests commit, no PR); data invented
#[tokio::test]
async fn failed_fetches_are_not_cached() {
    let cache = DiskCache::new("cache-test-errors", TTL);
    let error = cache.get_or_fetch("key", async { Err(anyhow!("HTTP 503")) }, verbatim).await.unwrap_err();
    assert_eq!(error.to_string(), "HTTP 503");
    let runs = AtomicUsize::new(0);
    assert_eq!(cache.get_or_fetch("key", fetch(&runs, "ok"), verbatim).await.unwrap(), "ok");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

// Origin: bug — answers cached before they were decoded (hunter finding 9883); data invented
#[tokio::test]
async fn only_answers_that_decode_are_cached() {
    let number = |text: &str| text.parse::<u32>().with_context(|| format!("decoding {text:?}"));
    let cache = DiskCache::new("cache-test-decode", TTL);
    let runs = AtomicUsize::new(0);
    let error = cache.get_or_fetch("key", fetch(&runs, "<html>"), number).await.unwrap_err();
    assert_eq!(error.to_string(), r#"decoding "<html>""#);
    assert_eq!(cache.get_or_fetch("key", fetch(&runs, "1"), number).await.unwrap(), 1);
    assert_eq!(cache.get_or_fetch("key", fetch(&runs, "2"), number).await.unwrap(), 1, "stored once it decodes");
    assert_eq!(runs.load(Ordering::SeqCst), 2);

    // A fresh one stored by an earlier version, which decoded it otherwise.
    cache.get_or_fetch("other", fetch(&runs, "<html>"), verbatim).await.unwrap();
    assert_eq!(cache.get_or_fetch("other", fetch(&runs, "3"), number).await.unwrap(), 3, "asked again");
    assert_eq!(cache.get_or_fetch("other", fetch(&runs, "4"), number).await.unwrap(), 3, "and replaced");
    assert_eq!(runs.load(Ordering::SeqCst), 4);
}

// Origin: bug — a failing cache write failed the fetched answer, a3b8371 (PR #3, Flourish finding 6007); data invented
#[tokio::test]
async fn an_unwritable_cache_still_answers() {
    // A file where the cache directory should be: storing the answer fails.
    let dir = root().unwrap().join("cache-test-unwritable");
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::write(&dir, "").unwrap();
    let cache = DiskCache::new("cache-test-unwritable", TTL);
    let runs = AtomicUsize::new(0);
    assert_eq!(cache.get_or_fetch("key", fetch(&runs, "ok"), verbatim).await.unwrap(), "ok");
    assert_eq!(
        cache.get_or_fetch("key", fetch(&runs, "again"), verbatim).await.unwrap(),
        "again",
        "nothing was stored"
    );
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

// Origin: feature — atomic cache writes, aac781a (exhaustive tests commit, no PR); data invented
#[test]
fn readers_never_see_half_written_files() {
    let dir = root().unwrap().join("cache-test-atomic");
    let path = dir.join("board.xml");
    let size = 1 << 20;
    let versions = *b"ab";
    let versions = versions.map(|c| String::from_utf8(vec![c; size]).unwrap());
    write_atomic(&path, &versions[0]).unwrap();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let reader = s.spawn(|| {
            let mut reads = 0;
            while !done.load(Ordering::SeqCst) || reads == 0 {
                let text = std::fs::read(&path).unwrap();
                assert_eq!(text.len(), size, "a partial file");
                assert!(text.iter().all(|&b| b == text[0]), "a mix of two writes");
                reads += 1;
            }
        });
        let mut writers = Vec::new();
        for text in &versions {
            writers.push(s.spawn(|| (0..20).for_each(|_| write_atomic(&path, text).unwrap())));
        }
        for writer in writers {
            writer.join().unwrap();
        }
        done.store(true, Ordering::SeqCst);
        reader.join().unwrap();
    });
    let files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(files, ["board.xml"], "no temporary files are left");
}
// Origin: feature — tests use a temporary cache root, aac781a (exhaustive tests commit, no PR); data invented
#[test]
fn tests_never_use_the_users_cache() {
    let root = root().unwrap();
    assert!(root.starts_with(std::env::temp_dir()), "{}", root.display());
}
