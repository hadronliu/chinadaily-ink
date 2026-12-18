//! 字体发现：显式路径 → ./fonts/ 目录 → 可执行文件上溯的 fonts/ → 系统字体候选。
use crate::{Error, Result};
use std::path::{Path, PathBuf};

/// macOS 优先 Hiragino（体积小、字符覆盖好），Linux/Windows 给出常见候选。
const SYSTEM_CANDIDATES: &[&str] = &[
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    "/System/Library/Fonts/STHeiti Medium.ttc",
    "/System/Library/Fonts/STHeiti Light.ttc",
    "/System/Library/Fonts/PingFang.ttc",
    "/System/Library/Fonts/Songti.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    "C:\\Windows\\Fonts\\msyh.ttc",
    "C:\\Windows\\Fonts\\simhei.ttf",
];

pub(crate) fn load(preferred: Option<&Path>) -> Result<Vec<u8>> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = preferred {
        candidates.push(p.to_path_buf());
    }
    candidates.extend(font_files(Path::new("fonts")));
    // 从别的工作目录启动（launchd、直接双击）时，按可执行文件位置找回项目自带的 fonts/：
    // target/release/<bin> 上溯两级，target/debug/examples/<bin> 上溯三级。
    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
        for up in [2, 3] {
            if let Some(root) = dir.ancestors().nth(up) {
                candidates.extend(font_files(&root.join("fonts")));
            }
        }
    }
    candidates.extend(SYSTEM_CANDIDATES.iter().map(PathBuf::from));
    for path in candidates {
        // 空文件或过小的碎片直接视为不可用，继续尝试下一个候选。
        if let Ok(bytes) = std::fs::read(&path) {
            if bytes.len() > 1024 {
                return Ok(bytes);
            }
        }
    }
    Err(Error::NoFont)
}

/// 目录下的字体文件（按文件名排序，保证选定结果稳定）。
fn font_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            matches!(
                p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(),
                Some("ttf") | Some("otf") | Some("ttc")
            )
        })
        .collect();
    found.sort();
    found
}
