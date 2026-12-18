//! chinadaily-ink CLI：取数 → 渲染 → 推屏（或 --dry-run 落盘 PNG）。
use chinadaily_ink::{Layout, PushOptions, Schedule};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "用法：chinadaily-ink [选项]
  --daemon            长驻模式：保持设备连接，按 --daily / --interval 定时刷新（推荐配 launchd）
  --daily <HH:MM>     每天刷新时刻（本地时间），默认 08:00
  --interval <秒>     改为每隔 N 秒刷新一次（优先于 --daily），最小 60
  --target <IP|ID>    设备目标（默认 CHINADAILY_DEVICE_TARGET，再默认自动发现）
  --format <F>        mono | gray4 | gray16（默认 gray4）
  --layout <L>        standard（头条 24px + 简讯 12px）| large（全部 24px），默认 standard
  --font <PATH>       字体路径（默认 CHINADAILY_FONT，再默认 fonts/ 内置点阵字体）
  --base-url <URL>    覆盖首页地址（调试 / 测试用）
  --dry-run <FILE>    只抓取渲染并保存 PNG，不连接设备
  --help              显示帮助

环境变量（均可选）：CHINADAILY_DEVICE_TARGET、CHINADAILY_FONT、CHINADAILY_BASE_URL、
CHINADAILY_DAILY（HH:MM）、CHINADAILY_INTERVAL（秒）；CLI 启动时自动加载当前目录 .env";

fn main() -> ExitCode {
    load_dotenv();
    let mut target = std::env::var("CHINADAILY_DEVICE_TARGET").ok().filter(|s| !s.is_empty());
    let mut font: Option<PathBuf> = std::env::var("CHINADAILY_FONT").ok().map(PathBuf::from);
    let mut base_url = std::env::var("CHINADAILY_BASE_URL").ok().filter(|s| !s.is_empty());
    let mut dry_run: Option<PathBuf> = None;
    let mut format = chinadaily_ink::ImageFormat::Gray4;
    let mut layout = Layout::Standard;
    let mut daemon = false;
    // 默认每天 08:00；环境变量可改时刻或改成按秒间隔，CLI 参数再覆盖。
    let mut daily = (8, 0);
    let mut interval: Option<u64> = std::env::var("CHINADAILY_INTERVAL").ok().and_then(|s| s.parse().ok());
    if let Some(text) = std::env::var("CHINADAILY_DAILY").ok().filter(|s| !s.is_empty()) {
        daily = parse_daily_arg(&text);
    }
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next().unwrap_or_else(|| {
                eprintln!("缺少 {arg} 的值\n{USAGE}");
                std::process::exit(2);
            })
        };
        match arg.as_str() {
            "--daemon" => daemon = true,
            "--daily" => {
                daily = parse_daily_arg(&value());
                interval = None;
            }
            "--interval" => {
                let text = value();
                interval = Some(text.parse::<u64>().ok().filter(|secs| *secs >= 60).unwrap_or_else(|| {
                    eprintln!("--interval 应为不小于 60 的秒数\n{USAGE}");
                    std::process::exit(2);
                }));
            }
            "--target" => target = Some(value()),
            "--font" => font = Some(PathBuf::from(value())),
            "--base-url" => base_url = Some(value()),
            "--dry-run" => dry_run = Some(PathBuf::from(value())),
            "--format" => match value().as_str() {
                "mono" => format = chinadaily_ink::ImageFormat::Mono,
                "gray4" => format = chinadaily_ink::ImageFormat::Gray4,
                "gray16" => format = chinadaily_ink::ImageFormat::Gray16,
                _ => return exit_usage("format 只能是 mono、gray4 或 gray16"),
            },
            "--layout" => match value().as_str() {
                "standard" => layout = Layout::Standard,
                "large" => layout = Layout::Large,
                _ => return exit_usage("layout 只能是 standard 或 large"),
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ => return exit_usage(&format!("未知参数：{arg}")),
        }
    }
    let schedule = match interval {
        Some(secs) => Schedule::Interval { secs },
        None => Schedule::Daily { hour: daily.0, minute: daily.1 },
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("无法启动 tokio 运行时");
    let config = chinadaily_ink::Config { base_url, font_path: font };
    let push_options = PushOptions { target, format, ..Default::default() };
    if daemon {
        if dry_run.is_some() {
            return exit_usage("--daemon 与 --dry-run 不能同时使用");
        }
        println!(
            "[daemon] 启动：{}（{}）",
            schedule.describe(),
            push_options.target.as_deref().unwrap_or("自动发现设备")
        );
        runtime.block_on(chinadaily_ink::run_daemon(&config, &push_options, layout, schedule));
    }
    match runtime.block_on(chinadaily_ink::run_once(&config, &push_options, layout, dry_run.as_deref())) {
        Ok(page) => {
            println!("{}", page.summary_text());
            if let Some(path) = &dry_run {
                println!("已渲染：{}", path.display());
            } else {
                println!("已推送到设备");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("失败：{e}");
            ExitCode::FAILURE
        }
    }
}

fn parse_daily_arg(text: &str) -> (u32, u32) {
    chinadaily_ink::parse_daily(text).unwrap_or_else(|| {
        eprintln!("--daily / CHINADAILY_DAILY 应为 HH:MM（24 小时制）\n{USAGE}");
        std::process::exit(2);
    })
}

/// 极简 .env 加载：只认 KEY=VALUE 行，不覆盖已存在的环境变量。
fn load_dotenv() {
    let Ok(content) = std::fs::read_to_string(".env") else { return };
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim().trim_matches('"');
            if std::env::var(key).is_err() {
                std::env::set_var(key, value);
            }
        }
    }
}

fn exit_usage(message: &str) -> ExitCode {
    eprintln!("{message}\n{USAGE}");
    ExitCode::FAILURE
}
