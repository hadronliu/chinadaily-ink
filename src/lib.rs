//! China Daily 墨水屏日报 SDK：首页取数 → 渲染 400×300 PNG → Zectrix 设备推屏。
//!
//! 入口：[`fetch_front_page`]（取数）、[`render_front_page`](渲染)、[`push`]（推屏），
//! 或用 [`run_once`] 串起全流程。定时刷新见 [`run_daemon`] 与 [`Schedule`]。
//! CLI 见 `chinadaily-ink` 二进制。
mod chinadaily;
mod font;
mod html;
mod push;
mod render;

pub use chinadaily::{fetch_front_page, fetch_front_page_with_retry};
pub use push::{push, PushOptions};
pub use render::Layout;
pub use zectrix_sdk::ImageFormat;
use zectrix_sdk::Event;

use chrono::{DateTime, Duration, Local, LocalResult, NaiveDate};
use std::path::PathBuf;
use std::time::Duration as StdDuration;

/// SDK 所有操作返回业务错误，不暴露 HTTP / 协议细节。
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("网络请求失败：{0}")]
    Http(String),
    #[error("China Daily 首页无法识别（没有找到任何文章链接），可能页面已改版")]
    BadPage,
    #[error("找不到可用字体，请用 CHINADAILY_FONT 指向 ttf/otf/ttc 文件")]
    NoFont,
    #[error("渲染失败：{0}")]
    Render(String),
    #[error("设备推送失败：{0}")]
    Device(#[from] zectrix_sdk::Error),
}
impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        Self::Http(e.to_string())
    }
}

/// 取数配置。`base_url` 默认官网首页，测试时指向本地假站点。
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub base_url: Option<String>,
    pub font_path: Option<PathBuf>,
}
impl Config {
    pub fn from_env() -> Self {
        Self {
            base_url: std::env::var("CHINADAILY_BASE_URL").ok().filter(|s| !s.is_empty()),
            font_path: std::env::var("CHINADAILY_FONT").ok().map(PathBuf::from),
        }
    }
}

/// 一条头条：标题与文章地址。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Headline {
    pub title: String,
    pub url: String,
}

/// 一次取数得到的首页头条，按版面顺序：轮播大图 → 右侧焦点图 → 焦点标题列表。
#[derive(Clone, Debug)]
pub struct FrontPage {
    pub headlines: Vec<Headline>,
    pub generated_at: DateTime<Local>,
}
impl FrontPage {
    /// 头条（版面第一位），渲染为 24px 大字。
    pub fn lead(&self) -> Option<&Headline> {
        self.headlines.first()
    }
    /// CLI / 日志用的多行摘要：首行条数，其后逐条标题。
    pub fn summary_text(&self) -> String {
        let mut s = format!("共 {} 条", self.headlines.len());
        for (i, h) in self.headlines.iter().enumerate() {
            s.push_str(&format!("\n{}. {}", i + 1, h.title));
        }
        s
    }
}

/// 刷新计划。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Schedule {
    /// 每天固定时刻刷新（本地时间）。
    Daily { hour: u32, minute: u32 },
    /// 每隔固定秒数刷新。
    Interval { secs: u64 },
}
impl Schedule {
    /// 日志用的单行描述。
    pub fn describe(&self) -> String {
        match self {
            Self::Daily { hour, minute } => format!("每天 {hour:02}:{minute:02} 刷新"),
            Self::Interval { secs } => format!("每 {secs} 秒刷新"),
        }
    }
}

/// 解析 "HH:MM"（24 小时制，小时可写一位或两位）；不是时刻返回 None。
pub fn parse_daily(text: &str) -> Option<(u32, u32)> {
    let (hour, minute) = text.trim().split_once(':')?;
    let hour: u32 = hour.parse().ok()?;
    let minute: u32 = minute.parse().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

/// 渲染 400×300 灰度 PNG。`font_bytes` 来自 [`load_font`]。
pub fn render_front_page(page: &FrontPage, font_bytes: &[u8], layout: Layout) -> Result<Vec<u8>> {
    render::render(page, font_bytes, layout)
}

/// 加载字体：优先 `preferred`，其次 fonts/ 目录与系统字体。
pub fn load_font(preferred: Option<&std::path::Path>) -> Result<Vec<u8>> {
    font::load(preferred)
}

/// 取数 + 渲染 + 推屏一条龙。`dry_run` 提供“Yes 路径”时只落盘 PNG 不碰设备。
pub async fn run_once(
    config: &Config,
    push_options: &PushOptions,
    layout: Layout,
    dry_run: Option<&std::path::Path>,
) -> Result<FrontPage> {
    let page = chinadaily::fetch_front_page(config).await?;
    let font = font::load(config.font_path.as_deref())?;
    let png = render::render(&page, &font, layout)?;
    if let Some(path) = dry_run {
        std::fs::write(path, &png).map_err(|e| Error::Render(e.to_string()))?;
    } else {
        push(&png, push_options).await?;
    }
    Ok(page)
}

/// 长驻模式：设备连接只建立一次并保持，按 `schedule` 定时刷新。
/// 该固件在管理连接关闭后会恢复原画面，常显必须维持会话；
/// 会话异常结束后自动重连（10 秒起、封顶 5 分钟的退避，设备关机时不刷日志）。
/// 适配 launchd KeepAlive 常驻进程。
/// 启动即刷新一帧（屏幕不留空），之后到点刷新；睡眠错过的时刻在唤醒后补发。
/// 全部日志走 stderr（无缓冲，launchd 落盘实时可见）。
pub async fn run_daemon(config: &Config, push_options: &PushOptions, layout: Layout, schedule: Schedule) -> ! {
    let mut last_png: Option<Vec<u8>> = None;
    let mut planner = Planner::new(schedule);
    let mut reconnect_secs = RECONNECT_MIN_SECS;
    loop {
        let started = Local::now();
        if let Err(e) = daemon_session(config, push_options, layout, &mut planner, &mut last_png).await {
            dlog(&format!("会话结束：{e}，{reconnect_secs} 秒后重连"));
            // 稳定运行过一段时间的会话断开后按最短间隔重连；连不上的会话则逐步拉长间隔。
            let stable = (Local::now() - started).to_std().map(|d| d.as_secs() >= 60).unwrap_or(false);
            reconnect_secs = if stable { RECONNECT_MIN_SECS } else { (reconnect_secs * 2).min(RECONNECT_MAX_SECS) };
        }
        tokio::time::sleep(StdDuration::from_secs(reconnect_secs)).await;
    }
}

fn dlog(message: &str) {
    eprintln!("[daemon][{}] {message}", chrono::Local::now().format("%m-%d %H:%M:%S"));
}

async fn daemon_session(
    config: &Config,
    push_options: &PushOptions,
    layout: Layout,
    planner: &mut Planner,
    last_png: &mut Option<Vec<u8>>,
) -> Result<()> {
    let device = std::sync::Arc::new(push::open_device(push_options).await?);
    dlog(&format!(
        "设备连接已建立：{}（{}）",
        device.summary.address, device.summary.name
    ));
    // 事件排水：满足 SDK 单消费者契约；任何断开立即发信号中断主循环的定时长等待，
    // Mac 睡眠唤醒后 ~15 秒内（心跳超时判定）就能重连补帧，而不是等满下一个周期。
    let (drop_tx, mut drop_rx) = tokio::sync::watch::channel(());
    let drain_device = device.clone();
    tokio::spawn(async move {
        loop {
            let ended = match drain_device.next_event().await {
                Ok(Some(Event::Disconnected { reason })) => {
                    dlog(&format!("设备事件：断开（{reason:?}）"));
                    true
                }
                Ok(Some(event)) => {
                    dlog(&format!("设备事件：{event:?}"));
                    false
                }
                Ok(None) => {
                    dlog("设备事件：流结束");
                    true
                }
                Err(_) => true,
            };
            if ended {
                let _ = drop_tx.send(());
                break;
            }
        }
    });
    // 重连后先推上一帧缓存，屏幕尽快恢复，不必等首页取数。
    if let Some(png) = last_png.clone() {
        match push::show(&device, &png, push_options.format).await {
            Ok(()) => dlog("缓存帧已恢复"),
            Err(e) => return Err(e),
        }
    }
    loop {
        if planner.seconds_until_refresh(Local::now()) == 0 {
            match chinadaily::fetch_front_page(config).await {
                Ok(page) => {
                    let font = font::load(config.font_path.as_deref())?;
                    let png = render::render(&page, &font, layout)?;
                    push::show(&device, &png, push_options.format).await?;
                    *last_png = Some(png);
                    planner.succeeded(Local::now());
                    dlog(&format!(
                        "已刷新 {} 条：{}",
                        page.headlines.len(),
                        page.lead().map(|h| h.title.as_str()).unwrap_or("（无标题）")
                    ));
                }
                // 取数失败不断开设备会话：屏幕保留上一帧，稍后重试。
                Err(e) => {
                    planner.failed(Local::now());
                    dlog(&format!("取数失败，{} 分钟后重试：{e}", RETRY_DELAY_SECS / 60));
                }
            }
        }
        // 分片睡眠：每片醒来重读墙钟，到点、改时钟、睡眠唤醒都能及时纠正。
        let mut remaining = planner.seconds_until_refresh(Local::now());
        while remaining > 0 {
            let chunk = StdDuration::from_secs(remaining.min(MAX_SLEEP_CHUNK_SECS));
            tokio::select! {
                _ = tokio::time::sleep(chunk) => {}
                _ = drop_rx.changed() => {
                    return Err(Error::Device(zectrix_sdk::Error::Disconnected));
                }
            }
            remaining = planner.seconds_until_refresh(Local::now());
        }
    }
}

/// 取数失败后的重试间隔。
const RETRY_DELAY_SECS: i64 = 5 * 60;
/// 两次成功刷新之间的最小间隔，兜底防止时钟异常时反复刷屏。
const MIN_REFRESH_GAP_SECS: u64 = 60;
/// 等待刷新时刻时的最大睡眠分片。
const MAX_SLEEP_CHUNK_SECS: u64 = 60;
/// 会话断开后的重连间隔：最短 10 秒，连不上时逐次翻倍，封顶 5 分钟。
const RECONNECT_MIN_SECS: u64 = 10;
const RECONNECT_MAX_SECS: u64 = 5 * 60;

/// 刷新时刻表：纯状态机（不读时钟），便于用固定时间做单元测试。
///   - 从未成功过：立即刷新（daemon 启动即出一帧）。
///   - 上次失败：`retry_at` 时刻重试。
///   - Daily：上次成功早于今天的刷新点就等到今天这一轮（已过点则立即补发），否则等明天。
///   - Interval：上次成功之后满一个间隔。
struct Planner {
    schedule: Schedule,
    last_ok: Option<DateTime<Local>>,
    retry_at: Option<DateTime<Local>>,
}
impl Planner {
    fn new(schedule: Schedule) -> Self {
        Self { schedule, last_ok: None, retry_at: None }
    }

    /// 距下一次取数的秒数；0 表示现在就该取数。
    fn seconds_until_refresh(&self, now: DateTime<Local>) -> u64 {
        if let Some(at) = self.retry_at {
            return seconds_between(now, at);
        }
        let Some(last) = self.last_ok else { return 0 };
        let due = match self.schedule {
            Schedule::Daily { hour, minute } => {
                match local_slot(now.date_naive(), hour, minute) {
                    Some(slot) if last >= slot => slot + Duration::days(1),
                    Some(slot) => slot,
                    // 该本地时刻不存在（夏令时跳时）：退化为一天一次。
                    None => last + Duration::hours(24),
                }
            }
            Schedule::Interval { secs } => last + Duration::seconds(secs.max(1) as i64),
        };
        // 已过刷新点就立即取数；离刷新点很近时至少隔 MIN_REFRESH_GAP_SECS，兜底防止时钟异常时反复刷屏。
        match seconds_between(now, due) {
            0 => 0,
            secs => secs.max(MIN_REFRESH_GAP_SECS),
        }
    }

    fn succeeded(&mut self, at: DateTime<Local>) {
        self.last_ok = Some(at);
        self.retry_at = None;
    }

    fn failed(&mut self, at: DateTime<Local>) {
        self.retry_at = Some(at + Duration::seconds(RETRY_DELAY_SECS));
    }
}

/// `from` 到 `to` 的整秒数（不足一秒按一秒算；已过返回 0）。
fn seconds_between(from: DateTime<Local>, to: DateTime<Local>) -> u64 {
    let delta = (to - from).to_std().unwrap_or_default();
    delta.as_secs() + u64::from(delta.subsec_nanos() > 0)
}

/// 某天的本地时刻；夏令时跳时造成的空档返回 None，重复时刻取较早的一个。
fn local_slot(date: NaiveDate, hour: u32, minute: u32) -> Option<DateTime<Local>> {
    let naive = date.and_hms_opt(hour, minute, 0)?;
    Some(match naive.and_local_timezone(Local) {
        LocalResult::Single(dt) => dt,
        LocalResult::Ambiguous(dt, _) => dt,
        LocalResult::None => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, m, d, h, min, 0).single().unwrap()
    }

    #[test]
    fn daily_refreshes_on_start_then_at_the_slot() {
        let mut planner = Planner::new(Schedule::Daily { hour: 8, minute: 0 });
        // 07:30 启动：立即出一帧
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 7, 30)), 0);
        planner.succeeded(at(2026, 12, 17, 7, 30));
        // 今天 08:00 这一轮还没做：等到点
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 7, 30)), 30 * 60);
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 7, 59)), 60);
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 8, 0)), 0);
        planner.succeeded(at(2026, 12, 17, 8, 0));
        // 今天已刷新：等明天 08:00
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 8, 0)), 24 * 3600);
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 23, 0)), 9 * 3600);
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 18, 7, 59)), 60);
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 18, 8, 0)), 0);
    }

    #[test]
    fn daily_catches_up_a_slot_missed_while_asleep() {
        let mut planner = Planner::new(Schedule::Daily { hour: 8, minute: 0 });
        planner.succeeded(at(2026, 12, 16, 8, 0));
        // 电脑睡到 10:37 才醒：立即补发今天的
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 10, 37)), 0);
        planner.succeeded(at(2026, 12, 17, 10, 37));
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 10, 38)), (21 * 60 + 22) * 60);
    }

    #[test]
    fn interval_waits_a_full_interval() {
        let mut planner = Planner::new(Schedule::Interval { secs: 3600 });
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 10, 0)), 0);
        planner.succeeded(at(2026, 12, 17, 10, 0));
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 10, 30)), 1800);
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 11, 0)), 0);
    }

    #[test]
    fn failure_schedules_a_short_retry_until_it_succeeds() {
        let mut planner = Planner::new(Schedule::Daily { hour: 8, minute: 0 });
        planner.succeeded(at(2026, 12, 17, 8, 0));
        planner.failed(at(2026, 12, 18, 8, 0));
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 18, 8, 2)), 3 * 60);
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 18, 8, 5)), 0);
        // 重试成功后回到正常时刻表，而不是继续按 5 分钟重试。
        planner.succeeded(at(2026, 12, 18, 8, 5));
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 18, 8, 6)), (23 * 60 + 54) * 60);
    }

    #[test]
    fn success_is_never_followed_by_an_immediate_second_refresh() {
        let mut planner = Planner::new(Schedule::Interval { secs: 1 });
        planner.succeeded(at(2026, 12, 17, 8, 0));
        assert_eq!(planner.seconds_until_refresh(at(2026, 12, 17, 8, 0)), MIN_REFRESH_GAP_SECS);
    }

    #[test]
    fn parse_daily_accepts_clock_times_only() {
        assert_eq!(parse_daily("08:00"), Some((8, 0)));
        assert_eq!(parse_daily("8:5"), Some((8, 5)));
        assert_eq!(parse_daily(" 21:30 "), Some((21, 30)));
        assert_eq!(parse_daily("24:00"), None);
        assert_eq!(parse_daily("12:60"), None);
        assert_eq!(parse_daily("8"), None);
        assert_eq!(parse_daily("0800"), None);
        assert_eq!(parse_daily(""), None);
    }

    #[test]
    fn summary_lists_every_headline() {
        let page = FrontPage {
            headlines: vec![
                Headline { title: "Lead story".into(), url: String::new() },
                Headline { title: "Second".into(), url: String::new() },
            ],
            generated_at: at(2026, 12, 17, 8, 0),
        };
        assert_eq!(page.lead().map(|h| h.title.as_str()), Some("Lead story"));
        assert_eq!(page.summary_text(), "共 2 条\n1. Lead story\n2. Second");
    }
}
