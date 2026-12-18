//! 400×300 日报渲染。纯函数：FrontPage + 字体字节 + 版式 → PNG 字节。
//! 2bpp（Gray4）四灰阶设计：12px 等宽点阵字体（Fusion Pixel monospaced）阈值二值化渲染，
//! 字号只取 12px 基准的整数倍（12 / 24px），像素完美、笔画饱满无断笔。
//! 版式仿报纸「头条 + 简讯」：头条 24px 黑色大字，其余标题 12px 悬挂缩进列表，
//! 按剩余高度自动决定放下几条；灰阶只用于辅助信息（日期戳、行首标记、分隔线）。
//! 灰阶经线性光校准落在设备 gray4 调色板：黑 0 / 深灰 105 / 浅灰 210 / 白 255。
use crate::{Error, FrontPage, Headline, Result};
use ab_glyph::{point, Font as _, FontRef, Glyph, PxScaleFont, ScaleFont as _};
use image::{ImageFormat, Rgb, RgbImage};
use std::io::Cursor;

pub(crate) const WIDTH: u32 = 400;
pub(crate) const HEIGHT: u32 = 300;
const BLACK: u8 = 0;
const DARK: u8 = 105;
const LIGHT: u8 = 210;
const WHITE: u8 = 255;
const MARGIN: u32 = 16;
/// 底部留白：任何内容不得贴到屏幕下边界。
const BOTTOM_MARGIN: u32 = 10;
/// 页眉分隔线位置；其下依次是头条块和简讯列表。
const HEADER_RULE: u32 = 40;
/// 点阵字体基准 12px：字面高 10px + 下伸 2px，所有字号取整数倍。
const FONT_BASE: f32 = 12.0;
const ASCENT: f32 = 10.0;
const LEAD_SCALE: f32 = 2.0;
const TITLE: &str = "CHINA DAILY";

/// 版式。`Standard`：头条 24px + 简讯 12px（一屏 10 条左右：1 条头条 + 9 条简讯）；
/// `Large`：全部 24px（一屏 4~5 条），嫌 12px 小字偏小时使用。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Standard,
    Large,
}
impl Layout {
    fn list_scale(self) -> f32 {
        match self {
            Self::Standard => 1.0,
            Self::Large => 2.0,
        }
    }
    fn lead_max_lines(self) -> usize {
        match self {
            Self::Standard => 2,
            Self::Large => 3,
        }
    }
    fn item_max_lines(self) -> usize {
        match self {
            Self::Standard => 2,
            Self::Large => 3,
        }
    }
}

pub(crate) fn render(page: &FrontPage, font_bytes: &[u8], layout: Layout) -> Result<Vec<u8>> {
    let bad = |e: String| Error::Render(e);
    let font = FontRef::try_from_slice_and_index(font_bytes, 0)
        .map_err(|e| bad(format!("字体无法解析：{e}")))?;
    let mut img = RgbImage::from_pixel(WIDTH, HEIGHT, Rgb([WHITE, WHITE, WHITE]));

    let mut y = draw_header(&mut img, &font, page);
    let mut rest = page.headlines.as_slice();
    if let Some((lead, tail)) = rest.split_first() {
        y = draw_lead(&mut img, &font, lead, layout, y);
        rest = tail;
    }
    draw_list(&mut img, &font, rest, y, layout);

    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|e| bad(e.to_string()))?;
    Ok(png)
}

/// 页眉：左侧刊名，右侧本期时间戳（月-日 周几 时:分）；返回页眉下的起始 y。
fn draw_header(img: &mut RgbImage, font: &FontRef, page: &FrontPage) -> u32 {
    draw_text(img, &scale(font, 2.0), TITLE, MARGIN as f32, 30.0, BLACK);
    let stamp = scale(font, 1.0);
    let text = page.generated_at.format("%m-%d %a %H:%M").to_string();
    let w = text_width(&stamp, &text);
    draw_text(img, &stamp, &text, (WIDTH - MARGIN) as f32 - w, 29.0, DARK);
    hline(img, HEADER_RULE, MARGIN, WIDTH - MARGIN, LIGHT);
    HEADER_RULE + 1
}

/// 头条块（全宽、不缩进）；头条下方以浅灰细线与简讯分隔。返回列表起始 y。
fn draw_lead(img: &mut RgbImage, font: &FontRef, lead: &Headline, layout: Layout, y: u32) -> u32 {
    let face = scale(font, LEAD_SCALE);
    let lines = wrap(&face, &printable(font, &fold_typography(&lead.title)), (WIDTH - 2 * MARGIN) as f32, layout.lead_max_lines());
    let pitch = line_pitch(LEAD_SCALE);
    for (i, line) in lines.iter().enumerate() {
        draw_text(img, &face, line, MARGIN as f32, (y + i as u32 * pitch + ascent(LEAD_SCALE)) as f32, BLACK);
    }
    let rule = y + lines.len() as u32 * pitch + 2;
    hline(img, rule, MARGIN, WIDTH - MARGIN, LIGHT);
    rule + 8
}

/// 简讯列表：悬挂缩进（行首标记列在左，续行与首行文字左对齐）。
fn draw_list(img: &mut RgbImage, font: &FontRef, items: &[Headline], y: u32, layout: Layout) {
    let mul = layout.list_scale();
    let face = scale(font, mul);
    let (planned, _) = plan_list(font, items, y, layout);
    let mut y = y;
    for (_, lines) in planned {
        draw_marker(img, y, mul);
        for (i, line) in lines.iter().enumerate() {
            draw_text(img, &face, line, text_x(mul) as f32, (y + i as u32 * line_pitch(mul) + ascent(mul)) as f32, BLACK);
        }
        y += lines.len() as u32 * line_pitch(mul);
    }
}

/// 简讯列表排版：返回 (标题下标, 该条的文字行) 与占用高度，顺序即版面顺序。
/// 每条最多 `item_max_lines` 行；剩余高度放不下整条时先压成更少的行，仍放不下就停
/// （宁缺毋滥，不挤出版心）。
pub(crate) fn plan_list(
    font: &FontRef,
    items: &[Headline],
    top: u32,
    layout: Layout,
) -> (Vec<(usize, Vec<String>)>, u32) {
    let mul = layout.list_scale();
    let face = scale(font, mul);
    let pitch = line_pitch(mul);
    let max_w = (WIDTH - MARGIN - text_x(mul)) as f32;
    let bottom = HEIGHT - BOTTOM_MARGIN;
    let mut planned = Vec::new();
    let mut y = top;
    for (index, item) in items.iter().enumerate() {
        let text = printable(font, &fold_typography(&item.title));
        let mut lines = wrap(&face, &text, max_w, layout.item_max_lines());
        while lines.len() > 1 && y + lines.len() as u32 * pitch > bottom {
            lines = wrap(&face, &text, max_w, lines.len() - 1);
        }
        if y + lines.len() as u32 * pitch > bottom {
            break;
        }
        y += lines.len() as u32 * pitch;
        planned.push((index, lines));
    }
    (planned, y - top)
}

/// 行首方块标记，与 x 高度中线对齐；用深灰，把纯黑留给标题文字。
fn draw_marker(img: &mut RgbImage, y: u32, mul: f32) {
    let size = (3.0 * mul).round() as u32;
    let center = y + ascent(mul) - (3.0 * mul) as u32;
    let top = center - size / 2;
    rect(img, MARGIN as f32, top as f32, (MARGIN + size) as f32, (top + size) as f32, DARK);
}

/// 把标题整理成点阵字体适于排版的文本：各种空白折叠为单个空格并去首尾；
/// 弯引号、长破折号等全角标点换成 ASCII 写法（等宽字体里半角只占一半宽度），
/// 省略号展开成三点；控制字符、零宽字符、乱码替换符直接删除。
pub(crate) fn fold_typography(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if ch.is_control() || ('\u{200B}'..='\u{200F}').contains(&ch) || matches!(ch, '\u{FEFF}' | '\u{FFFD}') {
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        match ch {
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{201C}' | '\u{201D}' => out.push('"'),
            '\u{2013}' | '\u{2014}' | '\u{2212}' => out.push('-'),
            '\u{2026}' => out.push_str("..."),
            _ => out.push(ch),
        }
    }
    out
}

/// 字体里没有的字形（glyph 0 = .notdef）换成 "?"，避免画出方块。
fn printable(font: &FontRef, text: &str) -> String {
    text.chars().map(|ch| if font.glyph_id(ch).0 == 0 { '?' } else { ch }).collect()
}

/// 贪心按词换行，最多 `max_lines` 行；放不下的内容在末行以「…」截断。
/// 单个词就超宽（超长词）时按字符硬切。
pub(crate) fn wrap(font: &PxScaleFont<FontRef>, text: &str, max_w: f32, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split(' ').filter(|w| !w.is_empty()) {
        for piece in split_wide_word(font, word, max_w) {
            let candidate = if line.is_empty() { piece.clone() } else { format!("{line} {piece}") };
            if text_width(font, &candidate) <= max_w {
                line = candidate;
            } else {
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                line = piece;
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines.max(1));
        let last = lines.last_mut().expect("至少保留一行");
        // 优先整词回退，不在词中间截断；整行只有一个超长词时才逐字符退。
        while !last.is_empty() && text_width(font, &format!("{last}…")) > max_w {
            match last.rfind(' ') {
                Some(space) => last.truncate(space),
                None => {
                    last.pop();
                }
            }
        }
        *last = format!("{}…", last.trim_end());
    }
    lines
}

fn split_wide_word(font: &PxScaleFont<FontRef>, word: &str, max_w: f32) -> Vec<String> {
    if text_width(font, word) <= max_w {
        return vec![word.to_string()];
    }
    let mut pieces = Vec::new();
    let mut piece = String::new();
    for ch in word.chars() {
        if !piece.is_empty() && text_width(font, &format!("{piece}{ch}")) > max_w {
            pieces.push(std::mem::take(&mut piece));
        }
        piece.push(ch);
    }
    if !piece.is_empty() {
        pieces.push(piece);
    }
    pieces
}

fn scale<'a>(font: &FontRef<'a>, mul: f32) -> PxScaleFont<FontRef<'a>> {
    font.clone().into_scaled(FONT_BASE * mul)
}

/// 基线到行顶的距离（字面高 10px 的整数倍）。
fn ascent(mul: f32) -> u32 {
    (ASCENT * mul) as u32
}

/// 简讯文字的左边界：悬挂缩进，行首标记列在左，续行与首行文字左对齐。
fn text_x(mul: f32) -> u32 {
    MARGIN + (10.0 * mul) as u32
}

/// 行距：12px 字 15px 一行（3px 行间隙），24px 字 28px 一行。
fn line_pitch(mul: f32) -> u32 {
    match mul {
        1.0 => 15,
        2.0 => 28,
        _ => (FONT_BASE * mul) as u32 + 4,
    }
}

fn text_width(font: &PxScaleFont<FontRef>, text: &str) -> f32 {
    text.chars().map(|ch| font.h_advance(font.glyph_id(ch))).sum()
}

/// 阈值二值化文字：覆盖率 ≥ 0.5 记为全量墨色，否则留白。
/// 12px 基准等宽点阵字体在整数倍字号下笔画与像素网格严格对齐，渲染无损。
fn draw_text(img: &mut RgbImage, font: &PxScaleFont<FontRef>, text: &str, x: f32, baseline: f32, ink: u8) {
    let mut pen = x;
    for ch in text.chars() {
        let mut glyph: Glyph = font.scaled_glyph(ch);
        glyph.position = point(pen, baseline);
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|dx, dy, coverage| {
                if coverage < 0.5 {
                    return;
                }
                let px = bounds.min.x as i64 + dx as i64;
                let py = bounds.min.y as i64 + dy as i64;
                if px < 0 || py < 0 || px >= WIDTH as i64 || py >= HEIGHT as i64 {
                    return;
                }
                img.put_pixel(px as u32, py as u32, Rgb([ink, ink, ink]));
            });
        }
        pen += font.h_advance(font.glyph_id(ch));
    }
}

fn rect(img: &mut RgbImage, x0: f32, y0: f32, x1: f32, y1: f32, gray: u8) {
    let (x0, x1) = (x0.max(0.0).min(WIDTH as f32) as u32, x1.max(0.0).min(WIDTH as f32) as u32);
    let (y0, y1) = (y0.max(0.0).min(HEIGHT as f32) as u32, y1.max(0.0).min(HEIGHT as f32) as u32);
    for y in y0..y1 {
        for x in x0..x1 {
            img.put_pixel(x, y, Rgb([gray, gray, gray]));
        }
    }
}

fn hline(img: &mut RgbImage, y: u32, x0: u32, x1: u32, gray: u8) {
    for x in x0..x1 {
        img.put_pixel(x, y, Rgb([gray, gray, gray]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};

    /// 2026-12-17 首页快照里的真实标题，长短兼有。
    const SAMPLE_TITLES: [&str; 14] = [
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

    fn page(titles: &[&str]) -> FrontPage {
        FrontPage {
            headlines: titles
                .iter()
                .map(|t| Headline { title: (*t).into(), url: String::new() })
                .collect(),
            generated_at: Local.with_ymd_and_hms(2026, 12, 17, 8, 0, 0).unwrap(),
        }
    }

    fn load_font_or_skip() -> Option<Vec<u8>> {
        match crate::font::load(None) {
            Ok(f) => Some(f),
            Err(_) => {
                eprintln!("跳过渲染测试：本机无中文字体");
                None
            }
        }
    }

    #[test]
    fn render_produces_400x300_png_using_only_palette_grays() {
        let Some(bytes) = load_font_or_skip() else { return };
        for layout in [Layout::Standard, Layout::Large] {
            let png = render(&page(&SAMPLE_TITLES), &bytes, layout).unwrap();
            let img = image::load_from_memory(&png).unwrap().to_rgb8();
            assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
            for (_, _, pixel) in img.enumerate_pixels() {
                let v = pixel[0];
                assert!(v == BLACK || v == DARK || v == LIGHT || v == WHITE, "{layout:?} 出现调色板之外的灰度 {v}");
            }
        }
    }

    /// 最坏情况（条数多、每条都超长）也不许画出版心：左右边距列与底部留白行必须纯白。
    #[test]
    fn long_pages_keep_margins_clear() {
        let Some(bytes) = load_font_or_skip() else { return };
        let long = "Supreme court weighs landmark climate ruling with far-reaching consequences ";
        let titles: Vec<String> = (0..30).map(|i| format!("{long}{long}#{i}")).collect();
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        for layout in [Layout::Standard, Layout::Large] {
            let png = render(&page(&titles), &bytes, layout).unwrap();
            let img = image::load_from_memory(&png).unwrap().to_rgb8();
            for y in 0..HEIGHT {
                for x in (0..MARGIN).chain(WIDTH - MARGIN + 1..WIDTH) {
                    assert_eq!(img.get_pixel(x, y)[0], WHITE, "{layout:?} 左右边距在 x={x} y={y} 处有内容");
                }
            }
            for y in HEIGHT - BOTTOM_MARGIN..HEIGHT {
                for x in 0..WIDTH {
                    assert_eq!(img.get_pixel(x, y)[0], WHITE, "{layout:?} 底部第 {y} 行在 x={x} 处有内容");
                }
            }
        }
    }

    #[test]
    fn standard_layout_fits_most_focus_headlines() {
        let Some(bytes) = load_font_or_skip() else { return };
        let front = page(&SAMPLE_TITLES);
        let font = FontRef::try_from_slice_and_index(&bytes, 0).unwrap();
        let list_top = HEADER_RULE + 1 + 2 * line_pitch(LEAD_SCALE) + 2 + 8; // 两行头条之后的列表起点
        let (planned, height) = plan_list(&font, &front.headlines[1..], list_top, Layout::Standard);
        // 13 条简讯里 6 条单行、其余折成两行：一屏放下 9 条，放不下的舍弃。
        assert_eq!(planned.len(), 9);
        assert!(list_top + height <= HEIGHT - BOTTOM_MARGIN, "列表不得越过底部留白");
        assert_eq!(planned.iter().map(|(_, lines)| lines.len()).max(), Some(2), "简讯最多两行");
        assert_eq!(planned.last().map(|(index, _)| *index), Some(8), "按版面顺序连续取前 9 条");
    }

    #[test]
    fn large_layout_fits_fewer_headlines() {
        let Some(bytes) = load_font_or_skip() else { return };
        let front = page(&SAMPLE_TITLES);
        let font = FontRef::try_from_slice_and_index(&bytes, 0).unwrap();
        let list_top = HEADER_RULE + 1 + 2 * line_pitch(LEAD_SCALE) + 2 + 8;
        let (planned, height) = plan_list(&font, &front.headlines[1..], list_top, Layout::Large);
        assert_eq!(planned.len(), 3, "大字版式一屏放 3 条");
        assert!(list_top + height <= HEIGHT - BOTTOM_MARGIN);
    }

    #[test]
    fn single_headline_renders_lead_without_list() {
        let Some(bytes) = load_font_or_skip() else { return };
        let png = render(&page(&["Only one story today"]), &bytes, Layout::Standard).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        // 头条区有墨，列表区（页眉下 100px 之后）全白。
        assert!(img.enumerate_pixels().any(|(_, y, p)| y > 45 && y < 75 && p[0] == BLACK));
        assert!(img.enumerate_pixels().all(|(_, y, p)| y < 100 || p[0] == WHITE));
    }

    fn face<'a>(bytes: &'a [u8], mul: f32) -> PxScaleFont<FontRef<'a>> {
        let font = FontRef::try_from_slice_and_index(bytes, 0).unwrap();
        scale(&font, mul)
    }

    #[test]
    fn wrap_keeps_short_headline_on_one_line() {
        let Some(bytes) = load_font_or_skip() else { return };
        let font = face(&bytes, 1.0);
        assert_eq!(wrap(&font, "Energy security, innovation emphasized", 358.0, 2), ["Energy security, innovation emphasized"]);
    }

    #[test]
    fn wrap_breaks_at_word_boundaries_and_fills_lines() {
        let Some(bytes) = load_font_or_skip() else { return };
        // 12px 等宽字体半角 6px：96px 放 16 个字符。
        let font = face(&bytes, 1.0);
        let lines = wrap(&font, "aa bb cccc ddddd ee", 96.0, 3);
        assert_eq!(lines, ["aa bb cccc ddddd", "ee"]);
        // 24px 时半角 12px：358px 放 29 个字符。
        let big = face(&bytes, 2.0);
        let lines = wrap(&big, "China, Brazil agree to work for closer relations", 358.0, 2);
        assert_eq!(lines, ["China, Brazil agree to work", "for closer relations"]);
    }

    #[test]
    fn wrap_truncates_beyond_max_lines_with_ellipsis() {
        let Some(bytes) = load_font_or_skip() else { return };
        let font = face(&bytes, 1.0);
        let words = "word ".repeat(40);
        let text = words.trim_end();
        let lines = wrap(&font, text, 180.0, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…'), "{lines:?}");
        for line in &lines {
            assert!(text_width(&font, line) <= 180.0, "{line:?} 超宽");
            assert_eq!(line, line.trim());
        }
        // 截断点落在词边界上，不留悬空的半个词。
        assert!(lines[1].trim_end_matches('…').ends_with("word"), "{lines:?}");
    }

    #[test]
    fn wrap_hard_breaks_overlong_word() {
        let Some(bytes) = load_font_or_skip() else { return };
        let font = face(&bytes, 1.0);
        let lines = wrap(&font, "abcdefghij1234567890", 60.0, 3);
        assert_eq!(lines, ["abcdefghij", "1234567890"]);
    }

    #[test]
    fn typography_is_folded_to_font_friendly_text() {
        assert_eq!(fold_typography("  Xi\u{2019}s \u{201C}plan\u{201D} \u{2014} ok\u{2026} "), "Xi's \"plan\" - ok...");
        assert_eq!(fold_typography("a\u{00A0}\n  b\tc"), "a b c");
        assert_eq!(fold_typography("x\u{200B}y\u{FFFD}z"), "xyz");
    }
}
