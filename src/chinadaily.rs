//! China Daily 首页抓取与解析：下载 HTML → 定位头条区 → 按版面顺序去重输出标题。
use crate::html;
use crate::{Config, Error, FrontPage, Headline, Result};
use chrono::Local;
use std::time::Duration as StdDuration;

const HOMEPAGE: &str = "https://www.chinadaily.com.cn/";
/// 实测服务端不按 UA 区分版式（移动端 UA 返回同一份 HTML），仍声明桌面 UA 以求稳定。
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
/// 单次请求超时；页面约 150 KB。
const FETCH_TIMEOUT: StdDuration = StdDuration::from_secs(20);
/// 取数失败时的重试间隔与总次数（唤醒后 Wi-Fi 未就绪、瞬时网络抖动都能靠它兜住）。
const RETRY_DELAY: StdDuration = StdDuration::from_secs(10);
const RETRIES: u32 = 3;

/// 首页头条区容器（桌面版式），class 以独立词元匹配：
/// 轮播大图 / 右侧焦点图 / 焦点标题列表。`mHome_*` 与 `Mobile_Show` 是同一批内容的移动端副本。
const FOCUS_CONTAINERS: [&str; 3] = ["Home_Focus_Swiper", "Home_Focus_Right_Pic", "Home_Focus_List"];
/// 低于这个条数就视为头条区定位失败（页面改版），改用全页兜底。
const MIN_FOCUS_HEADLINES: usize = 3;
/// 兜底时只认够长的链接文本，过滤栏目导航之类的短链接。
const MIN_FALLBACK_TITLE_CHARS: usize = 20;

pub(crate) struct Site {
    http: reqwest::Client,
    base: String,
}
impl Site {
    pub(crate) fn new(config: &Config) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(FETCH_TIMEOUT)
                .user_agent(USER_AGENT)
                .build()?,
            base: config.base_url.clone().unwrap_or_else(|| HOMEPAGE.into()),
        })
    }

    /// 下载首页 HTML；非 2xx 状态按业务错误上报。
    pub(crate) async fn homepage(&self) -> Result<String> {
        let response = self.http.get(&self.base).send().await?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Http(format!("首页返回 {status}")));
        }
        Ok(response.text().await?)
    }
}

/// 抓取首页头条（带重试）。`attempts` 为总尝试次数，每次失败后等待 `delay`。
pub async fn fetch_front_page_with_retry(
    config: &Config,
    attempts: u32,
    delay: StdDuration,
) -> Result<FrontPage> {
    let site = Site::new(config)?;
    let mut last_err = None;
    for attempt in 0..attempts.max(1) {
        if attempt > 0 {
            tokio::time::sleep(delay).await;
        }
        match fetch_once(&site).await {
            Ok(page) => return Ok(page),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.expect("至少尝试一次才可能到这里"))
}

/// 抓取首页头条：取数 → 解析 → 生成时间戳。
pub async fn fetch_front_page(config: &Config) -> Result<FrontPage> {
    fetch_front_page_with_retry(config, RETRIES, RETRY_DELAY).await
}

async fn fetch_once(site: &Site) -> Result<FrontPage> {
    let html = site.homepage().await?;
    let headlines = parse_headlines(&html)?;
    Ok(FrontPage { headlines, generated_at: Local::now() })
}

/// 首页 HTML → 头条列表（版面顺序，已按文章去重）。
/// 优先取头条区；头条区不足 MIN_FOCUS_HEADLINES 条时退回全页文章链接；一条都没有视为页面无法识别。
pub(crate) fn parse_headlines(html: &str) -> Result<Vec<Headline>> {
    let anchors = html::anchors(html);
    let mut seen = std::collections::HashSet::new();
    let mut headlines = Vec::new();
    for a in anchors.iter().filter(|a| !is_mobile(a)) {
        if focus_rank(a).is_none() {
            continue;
        }
        let Some(id) = article_id(&a.href) else { continue };
        if a.text.is_empty() || !seen.insert(id) {
            continue;
        }
        headlines.push(Headline { title: a.text.clone(), url: absolute_url(&a.href) });
    }
    if headlines.len() >= MIN_FOCUS_HEADLINES {
        return Ok(headlines);
    }
    for a in anchors.iter().filter(|a| !is_mobile(a)) {
        let Some(id) = article_id(&a.href) else { continue };
        if a.text.chars().count() < MIN_FALLBACK_TITLE_CHARS || !seen.insert(id) {
            continue;
        }
        headlines.push(Headline { title: a.text.clone(), url: absolute_url(&a.href) });
    }
    if headlines.is_empty() {
        return Err(Error::BadPage);
    }
    Ok(headlines)
}

/// 锚点所在头条区容器的优先级（0 = 轮播大图，最靠前）；不在头条区返回 None。
/// 取最近的那个匹配祖先，避免外层无关 class 干扰。
fn focus_rank(a: &html::Anchor) -> Option<usize> {
    a.ancestors.iter().rev().find_map(|(_, class)| {
        class.split_whitespace().find_map(|t| FOCUS_CONTAINERS.iter().position(|c| *c == t))
    })
}

/// 移动端副本：包在 `Mobile_Show` 里，或 class 以 `mHome_` 开头。
fn is_mobile(a: &html::Anchor) -> bool {
    a.ancestors.iter().any(|(_, class)| {
        class
            .split_whitespace()
            .any(|t| t == "Mobile_Show" || t.starts_with("mHome_"))
    })
}

/// 文章链接的规范路径 `/a/YYYYMM/DD/...`（去掉协议、域名、查询串），用作去重键；
/// 不是文章链接返回 None。
fn article_id(href: &str) -> Option<&str> {
    let start = href.find("/a/")?;
    let path = href[start..].split(['?', '#']).next()?;
    // 紧随 "/a/" 的必须是 YYYYMM/DD/。
    let date = path.get(3..13)?;
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    (digits(&date[..6]) && &date[6..7] == "/" && digits(&date[7..9]) && &date[9..10] == "/")
        .then_some(path)
}

/// 站内文章地址补全为可点击的绝对地址（首页里多为 `//www.chinadaily.com.cn/...` 协议相对写法）。
fn absolute_url(href: &str) -> String {
    if let Some(rest) = href.strip_prefix("//") {
        format!("https://{rest}")
    } else if href.starts_with('/') {
        format!("https://www.chinadaily.com.cn{href}")
    } else {
        href.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// 2026-12-17 抓取的真实首页快照。
    const SNAPSHOT: &str = include_str!("../tests/fixtures/homepage.html");

    #[test]
    fn snapshot_yields_focus_headlines_in_page_order_without_duplicates() {
        let headlines = parse_headlines(SNAPSHOT).unwrap();
        assert!(headlines.len() >= 10, "头条区应有十余条，实际 {}", headlines.len());
        assert_eq!(headlines[0].title, "Highlights of G20 Miami Summit");
        assert_eq!(headlines[1].title, "Energy security, innovation emphasized");
        assert_eq!(headlines[5].title, "Strategic stability of ties highlighted");
        assert!(headlines[6].title.starts_with("'Tong' named 2026 Cross-Strait"));
        let ids: Vec<&str> = headlines.iter().filter_map(|h| article_id(&h.url)).collect();
        let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len(), "同一文章不应重复出现");
        assert!(headlines.iter().all(|h| h.url.starts_with("https://www.chinadaily.com.cn/a/")));
        // 轮播里的 <img> 锚点和空 <em> 锚点没有文本，不能混进标题。
        assert!(headlines.iter().all(|h| h.title.chars().count() >= 10));
    }

    #[test]
    fn focus_region_wins_over_other_sections() {
        let html = r#"
          <div class="Home_China_Div"><h4><a href="/a/202612/17/WS0.html">Channel story that appears first in the markup</a></h4></div>
          <div class="Home_Focus_Swiper swiper-container"><h4><a href="//www.chinadaily.com.cn/a/202612/17/WS1.html">Lead story</a></h4></div>
          <div class="Home_Focus_List Pub_Border_Top"><li><h4><a href="/a/202612/16/WS2.html">Second story</a></h4></li></div>
          <div class="Home_Focus_Right_Pic"><h4><a href="/a/202612/16/WS3.html">Third story</a></h4></div>
        "#;
        let headlines = parse_headlines(html).unwrap();
        let titles: Vec<&str> = headlines.iter().map(|h| h.title.as_str()).collect();
        assert_eq!(titles, ["Lead story", "Second story", "Third story"]);
    }

    #[test]
    fn mobile_copies_are_ignored_in_focus_and_fallback() {
        let html = r#"
          <div class="Home_Focus_Swiper"><h4><a href="/a/202612/17/WS1.html">Desktop lead story</a></h4></div>
          <div class="Mobile_Show"><div class="Home_Focus_List"><h4><a href="/a/202612/17/WS2.html">Mobile duplicate list item</a></h4></div></div>
          <div class="mHome_Focus_Swiper"><h4><a href="/a/202612/17/WS3.html">Mobile duplicate lead item</a></h4></div>
        "#;
        // 只有 1 条，不足 MIN_FOCUS_HEADLINES，会触发全页兜底；兜底同样必须跳过移动端副本。
        let headlines = parse_headlines(html).unwrap();
        let titles: Vec<&str> = headlines.iter().map(|h| h.title.as_str()).collect();
        assert_eq!(titles, ["Desktop lead story"]);
    }

    #[test]
    fn falls_back_to_whole_page_when_focus_region_is_gone() {
        let html = r#"
          <nav><a href="/a/202612/17/NAV.html">China</a></nav>
          <div class="Home_PT"><h4><a href="/a/202612/17/WS1.html">A redesigned page still has a first story here</a></h4></div>
          <div class="Home_PT"><h4><a href="/a/202612/17/WS1.html">A redesigned page still has a first story here</a></h4></div>
          <div class="Home_PT"><h4><a href="/a/202612/17/WS2.html">And a second story with enough words to count</a></h4></div>
        "#;
        let headlines = parse_headlines(html).unwrap();
        let titles: Vec<&str> = headlines.iter().map(|h| h.title.as_str()).collect();
        assert_eq!(titles, ["A redesigned page still has a first story here", "And a second story with enough words to count"]);
    }

    #[test]
    fn unrecognized_page_is_an_error() {
        assert!(matches!(parse_headlines("<html><body><p>maintenance</p></body></html>"), Err(Error::BadPage)));
        assert!(matches!(parse_headlines(""), Err(Error::BadPage)));
    }

    #[test]
    fn article_id_accepts_only_dated_article_paths() {
        assert_eq!(article_id("//www.chinadaily.com.cn/a/202612/17/WS1.html"), Some("/a/202612/17/WS1.html"));
        assert_eq!(article_id("/a/202601/01/WS1.html?from=x#top"), Some("/a/202601/01/WS1.html"));
        assert_eq!(article_id("https://www.chinadaily.com.cn/a/202612/17/WS1.html"), Some("/a/202612/17/WS1.html"));
        assert_eq!(article_id("/a/202612/17/"), Some("/a/202612/17/"));
        assert_eq!(article_id("/a/2026/17/WS1.html"), None, "月份必须两位");
        assert_eq!(article_id("/a/202612/WS1.html"), None, "缺少日期段");
        assert_eq!(article_id("/a/20261217/WS1.html"), None);
        assert_eq!(article_id("/photo/202612/17/x.html"), None, "不是文章频道");
        assert_eq!(article_id("/a/"), None);
    }

    #[test]
    fn absolute_url_normalizes_protocol_relative_links() {
        assert_eq!(absolute_url("//www.chinadaily.com.cn/a/202612/17/WS1.html"), "https://www.chinadaily.com.cn/a/202612/17/WS1.html");
        assert_eq!(absolute_url("/a/202612/17/WS1.html"), "https://www.chinadaily.com.cn/a/202612/17/WS1.html");
        assert_eq!(absolute_url("https://x.example/a/202612/17/WS1.html"), "https://x.example/a/202612/17/WS1.html");
    }

    /// loopback 假站点：按剧本顺序依次响应，并记录收到的请求头。
    async fn fake_site(script: Vec<(u16, &'static str)>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let script = std::sync::Arc::new(std::sync::Mutex::new(script.into_iter().collect::<VecDeque<_>>()));
        let (task_requests, task_script) = (requests.clone(), script.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break };
                let (requests, script) = (task_requests.clone(), task_script.clone());
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buffer = [0u8; 2048];
                    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => raw.extend_from_slice(&buffer[..n]),
                        }
                    }
                    requests.lock().unwrap().push(String::from_utf8_lossy(&raw).to_string());
                    let (status, body) = script.lock().unwrap().pop_front().expect("请求次数超出剧本");
                    let reason = if status == 200 { "OK" } else { "Error" };
                    let response = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        (url, requests)
    }

    fn config_for(url: &str) -> Config {
        Config { base_url: Some(url.into()), font_path: None }
    }

    #[tokio::test]
    async fn retries_until_the_site_recovers() {
        let (url, requests) = fake_site(vec![(503, "busy"), (503, "busy"), (200, SNAPSHOT)]).await;
        let page = fetch_front_page_with_retry(&config_for(&url), 3, StdDuration::from_millis(10)).await.unwrap();
        assert_eq!(page.headlines[0].title, "Highlights of G20 Miami Summit");
        let requests = requests.lock().unwrap().clone();
        assert_eq!(requests.len(), 3, "两次失败后第三次成功");
        assert!(requests[0].starts_with("GET / HTTP/1.1"), "{}", requests[0]);
        assert!(requests[0].contains("Mozilla/5.0"), "应带浏览器 UA：{}", requests[0]);
    }

    #[tokio::test]
    async fn gives_up_after_last_attempt_with_last_error() {
        let (url, _) = fake_site(vec![(503, "busy"), (500, "broken")]).await;
        let err = fetch_front_page_with_retry(&config_for(&url), 2, StdDuration::from_millis(10)).await.unwrap_err();
        assert!(matches!(err, Error::Http(ref m) if m.contains("500")), "{err:?}");
    }
}
