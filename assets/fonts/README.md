# ZQL Web 离线基础字体（SIL OFL 1.1）

本目录存放 ZQL Web 端（GPUI-on-WASM）启动时通过同源静态资源加载的 3 份轻量基础字体，确保内网/离线部署零外部 CDN 依赖。

- **拉丁、数字、标点与等宽排版**：由本目录 3 份字体注册至 `cx.text_system().add_fonts(...)`。
- **简体中文、繁體中文与 Emoji 字形**：在浏览器端通过 `gpui_platform_web` 的 `CanvasFontFallback::EmojiAndCjk` 自动回退至宿主机系统字体，无需额外打包数十 MB 的 CJK 字体文件。

## 字体清单与来源

| 文件名 | 原始体积 | 用途 | 上游来源 | 许可证 |
| --- | --- | --- | --- | --- |
| `Inter-Regular.ttf` | ~303 KB | Web 工作台默认 UI 无衬线字体 | [Inter](https://github.com/rsms/inter)（The Inter Project Authors） | [SIL OFL 1.1](OFL-1.1.txt) |
| `NotoSans-Regular.ttf` | ~543 KB | 扩展拉丁/符号无衬线回退字体 | [Google Noto Fonts](https://github.com/notofonts/latin-greek-cyrillic)（Google Inc.） | [SIL OFL 1.1](OFL-1.1.txt) |
| `FiraMono-Medium.ttf` | ~169 KB | SQL 编辑器与结果表格等宽字体 | [Fira Mono](https://github.com/mozilla/Fira)（The Mozilla Foundation & Telefonica S.A.） | [SIL OFL 1.1](OFL-1.1.txt) |

## 构建与分发说明

- `scripts/build_web_ui.sh` 会将本目录 `.ttf` 字体连同 `.br` / `.gz` 预压缩伴随文件一并复制到发行静态目录的 `assets/fonts/` 下，经由 `crates/zql-server/src/web_static.rs` 以 `font/ttf` MIME 与不可变缓存（`Cache-Control: public, max-age=31536000, immutable`）对外提供服务。
- 再分发时请保留 [OFL-1.1.txt](OFL-1.1.txt) 中的版权声明与许可正文。
