//! 假站点集成测试：在 loopback HTTP 上模拟 China Daily 首页，
//! 用真实 reqwest 客户端走完整取数流程（沿用 zectrix "模拟设备先行" 的测试思路）。
use chinadaily_ink::{parse_daily, Config, Error, ImageFormat};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// 2026-12-17 抓取的真实首页快照。
const SNAPSHOT: &str = include_str!("fixtures/homepage.html");

/// 可注入剧本的假站点：正常首页 / 服务不可用 / 改版后没有文章链接。
#[derive(Clone, Copy)]
enum Script {
    Homepage,
    Unavailable,
    Redesigned,
}

struct FakeSite {
    url: String,
    hits: Arc<AtomicUsize>,
    /// 收到的请求头原文。
    requests: Arc<Mutex<Vec<String>>>,
}

impl FakeSite {
    async fn start(script: Script) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let state = (hits.clone(), requests.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break };
                let (hits, requests) = (state.0.clone(), state.1.clone());
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buffer = [0u8; 2048];
                    // GET 没有请求体，读到请求头结束即可。
                    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => raw.extend_from_slice(&buffer[..n]),
                        }
                    }
                    hits.fetch_add(1, Ordering::SeqCst);
                    requests.lock().unwrap().push(String::from_utf8_lossy(&raw).to_string());
                    let (status, reason, body) = match script {
                        Script::Homepage => (200, "OK", SNAPSHOT),
                        Script::Unavailable => (503, "Service Unavailable", "busy"),
                        Script::Redesigned => (200, "OK", "<html><body><p>We'll be right back.</p></body></html>"),
                    };
                    let head = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body.as_bytes()).await;
                });
            }
        });
        Self { url, hits, requests }
    }

    fn config(&self) -> Config {
        Config { base_url: Some(self.url.clone()), font_path: None }
    }
}

#[tokio::test]
async fn happy_path_parses_focus_headlines_with_browser_user_agent() {
    let site = FakeSite::start(Script::Homepage).await;
    let page = chinadaily_ink::fetch_front_page_with_retry(&site.config(), 3, StdDuration::ZERO).await.unwrap();
    assert_eq!(page.headlines[0].title, "Highlights of G20 Miami Summit");
    assert!(page.headlines.len() >= 10);
    assert_eq!(page.lead().map(|h| h.title.as_str()), Some("Highlights of G20 Miami Summit"));
    assert_eq!(site.hits.load(Ordering::SeqCst), 1, "成功就不该重试");
    let requests = site.requests.lock().unwrap().clone();
    assert!(requests[0].starts_with("GET / HTTP/1.1"), "{}", requests[0]);
    assert!(requests[0].to_ascii_lowercase().contains("user-agent: mozilla/5.0"), "{}", requests[0]);
}

#[tokio::test]
async fn service_unavailable_surfaces_http_error_without_rendering() {
    let site = FakeSite::start(Script::Unavailable).await;
    let err = chinadaily_ink::fetch_front_page_with_retry(&site.config(), 2, StdDuration::ZERO).await.unwrap_err();
    assert!(matches!(err, Error::Http(ref m) if m.contains("503")), "{err:?}");
    assert_eq!(site.hits.load(Ordering::SeqCst), 2, "应按次数重试");
}

#[tokio::test]
async fn redesigned_page_without_articles_is_reported_as_bad_page() {
    let site = FakeSite::start(Script::Redesigned).await;
    let err = chinadaily_ink::fetch_front_page_with_retry(&site.config(), 1, StdDuration::ZERO).await.unwrap_err();
    assert!(matches!(err, Error::BadPage), "{err:?}");
}

/// 渲染 + 假站联动：确认 run_once 的 dry-run 路径能产出合法 PNG，两种版式都可用。
#[tokio::test]
async fn dry_run_renders_png_without_device() {
    let site = FakeSite::start(Script::Homepage).await;
    let dir = std::env::temp_dir().join(format!("chinadaily-ink-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let options = chinadaily_ink::PushOptions { target: None, client_name: None, format: ImageFormat::Mono };
    for (layout, name) in [(chinadaily_ink::Layout::Standard, "news.png"), (chinadaily_ink::Layout::Large, "news-large.png")] {
        let png_path = dir.join(name);
        let page = chinadaily_ink::run_once(&site.config(), &options, layout, Some(&png_path)).await.unwrap();
        assert!(page.summary_text().contains("Highlights of G20 Miami Summit"));
        let png = std::fs::read(&png_path).unwrap();
        let img = image::load_from_memory(&png).unwrap();
        assert_eq!((img.width(), img.height()), (400, 300));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn daily_time_parsing_is_strict() {
    assert_eq!(parse_daily("08:00"), Some((8, 0)));
    assert_eq!(parse_daily("8:00"), Some((8, 0)));
    assert_eq!(parse_daily("24:00"), None);
}
