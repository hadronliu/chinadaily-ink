# 字体目录

本项目内置 **缝合像素字体 Fusion Pixel 12px（等宽字宽）**，
作者 TakWolf <https://takwolf.com> / <https://github.com/TakWolf/fusion-pixel-font>，
原始许可见 `fusion-pixel-LICENSE.txt`（OFL 1.1）。

渲染模块按以下顺序查找字体：

1. `CHINADAILY_FONT` 环境变量指定的路径
2. 当前目录 `fonts/` 下的字体文件（即内置点阵字体）
3. 可执行文件所在位置向上回溯的 `fonts/`（`cargo run` 的产物在 `target/debug/` 下）
4. 系统字体（macOS: Hiragino Sans GB / STHeiti / PingFang；Linux: Noto Sans CJK / 文泉驿；Windows: 微软雅黑）

想换其他点阵字体：替换本目录下的 TTF 即可。注意渲染使用**阈值二值化**且字号取
12px 基准的整数倍，任何以 12px 为基准设计的点阵字体都能获得像素级锐利效果；
等宽字宽下半角字符 6px，一行（版心 368px）约放 61 个字符。
