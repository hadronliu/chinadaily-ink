//! 用内置标题渲染示例日报到 sample.png / sample-large.png，不需要网络和设备，用于预览排版。
use chinadaily_ink::{FrontPage, Headline, Layout};
use chrono::{Local, TimeZone};

/// 取自 2026-12-17 首页头条区，长短标题兼有。
const TITLES: [&str; 14] = [
    "Highlights of G20 Miami Summit",
    "Energy security, innovation emphasized",
    "China, Brazil agree to work for closer relations",
    "Xi and Trump: Four meetings in 2026",
    "Marine economy touted as growth driver",
    "Strategic stability of ties highlighted",
    "'Tong' named 2026 Cross-Strait Character of the Year, Taiwan Affairs Office responds",
    "105 Ghanaians receive Chinese ambassador's annual scholarship awards",
    "Alcantara CEO: China's 15th Five-Year Plan a compass for circular businesses",
    "New tourist train to depart from Beijing on a six-day journey",
    "Glowing kapok bloom turns Guangzhou into a canvas of light and culture",
    "Rime ice transforms Zhushan National Forest Park in Shandong",
    "Caviar gives festive indulgence a new twist",
    "Snow creates serene image at the Wahuang Palace of legend in Hebei",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let page = FrontPage {
        headlines: TITLES
            .iter()
            .map(|title| Headline { title: (*title).into(), url: String::new() })
            .collect(),
        // 固定日期：示例图不随生成时间变化。
        generated_at: Local.with_ymd_and_hms(2026, 12, 17, 8, 0, 0).single().unwrap(),
    };
    let font = chinadaily_ink::load_font(None)?;
    for (layout, name) in [(Layout::Standard, "sample.png"), (Layout::Large, "sample-large.png")] {
        let png = chinadaily_ink::render_front_page(&page, &font, layout)?;
        std::fs::write(name, &png)?;
        println!("已生成 {name}（{} 字节）", png.len());
    }
    Ok(())
}
