# MdxWorkbench

用 Rust 制作、解包和还原 MDict 词典。支持 MDX 词条保序、MDD 资源分卷、AutoMdxBuilder A–D 模板、繁简通搜，以及 PDF 和 PDG 图像词典制作。

**[下载 Windows x64 便携版](https://github.com/fangquinlan/MdxWorkbench/releases/latest)** · [打包与解包](#打包解包与转换) · [模板制词](#模板索引和-pdf-工具) · [从源码构建](#构建)

在 Releases 的 Assets 中下载文件名以 `windows-x64.zip` 结尾的压缩包，解压后双击 `MdxWorkbench.exe`。首次使用可以把 `.mdx` 拖到程序图标上，解包结果会放在原文件旁的 `词典名_unpacked` 目录。

**Windows x64 只需 `MdxWorkbench.exe` 一个文件。** 双击打开中文菜单，操作完成或出错后会回到菜单，输入 `0` 退出。把 `.mdx`、`.mdd` 或 `build.toml` 拖到 EXE 上会先解包或制词，然后进入菜单。可选的 `MdxWorkbench.cmd` 使用相同流程。批处理请使用 `unpack`、`build` 等显式命令，执行一次即退出，失败返回非零状态码。运行 `.\MdxWorkbench.exe help` 可查看参数。

模板、词库、PDF 和 PDG 处理都在 Rust 进程内运行，无需 Python、原版 AutoMdxBuilder、外部转换工具或单独安装 VC++ 运行库。每本词典使用自己的材料目录；制作完成后，发布词典时请把 MDX、配套 CSS 和所有 MDD 分卷放在一起。

## 繁简转换与通搜

- **转换全文**：菜单 14 选择 UTF-8 文本，输入 `T` 转繁体、`S` 转简体，默认另存为 `原名_trad.txt`、`原名_simp.txt`。按行转换，保留 BOM 和原有换行。
- **只补词头**：菜单 2 选择 TXT，按回车使用默认输出名，在“自动补充繁简跳转”处输入 `y`。正文不转换。已有 `头发` 时会补 `頭髮 → @@@LINK=头发`；`发展` 和 `發展` 各自有释义时两者都保留。多个原词产生同一新词头时取首个，歧义词请显式写入源文件。
- **模板制词**：在 `build.toml` 的 `[global]` 节设置 `simp_trad_flg = true`，再用菜单 20。模板和普通 TXT 使用同一套 Rust 转换逻辑。

```powershell
.\MdxWorkbench.exe convert .\原文.txt s2twp .\台湾用语.txt
.\MdxWorkbench.exe bundle .\词条.txt .\词典.mdx --simp-trad
.\MdxWorkbench.exe relinks .\词头.txt .\跳转.txt
```

`convert` 也可写成 `opencc`。`s2t` / `t2s` 为通用简繁互转，`s2tw` / `tw2s` 处理台湾字形，`s2twp` / `tw2sp` 同时转换地区用词，`s2hk` / `hk2s` 处理香港字形。地区模式默认输出名为 `原名_模式.txt`。`relinks` 读取每行一个词头的列表，只输出需要补入的跳转词条。

## 打包、解包与转换

Rust 实现 `opencc-fmmseg` 和压缩词库已编译进 EXE。命令行参数中的方括号表示可选。

| 菜单 | 命令（接在 `MdxWorkbench.exe` 后） | 用途 |
|---|---|---|
| 1 | `unpack <MDX或MDD> [输出目录]` | 解出词条或资源，保存头信息和报告 |
| 2 | `bundle <源.txt> [输出.mdx] [--simp-trad]` | 自动包含 TXT 同目录的 `info.html` 和 `data` 资源目录 |
| 2 选目录 | `pack-mdx <源.txt或目录> <输出.mdx> [--info 说明.html] [--simp-trad]` | 只生成 MDX，目录会递归收集 TXT |
| 3 | `pack-mdd <资源目录> <输出.mdd> [--compact] [--split-mib 大小]` | 快速直写或 zlib 紧凑打包，可选分卷 |
| 4 | `inspect <MDX或MDD>` | 读取词条或资源并校验数据，显示版本、编码与数量 |
| 14 | `convert <源.txt> <模式> [输出.txt]` | 转换全文 |
| 命令行 | `relinks <词头.txt> <跳转.txt>` | 生成可合并到词典源的跳转 |

### 文件格式和输出

TXT 使用 UTF-8。每个文件按第一行判断格式：含制表符时按 `词目<TAB>正文` 逐行处理；多行正文请使用下面的格式。独占一行的 `</>` 是结束符。

```text
头发
<p>第一段释义。</p>
<p>第二段释义。</p>
</>
頭髮
@@@LINK=头发
</>
```

`bundle` 默认输出同名 MDX，有 `data` 时还生成同名 MDD。各文件先写到临时位置，按数字分卷、主卷、MDX 的顺序发布。目标或同名资源卷已存在时请换名。`pack-mdx` 适合只打正文、不自动带入相邻文件的场景。

解包默认写入源文件旁的 `词典名_unpacked`，重名时自动追加 `_2`、`_3` 等。显式输出目录须为新目录或空目录。有说明的 MDX 会导出 `词典名.info.html`；用 `bundle` 重打包时将说明命名为 `info.html`。`_MdxWorkbench` 存放元数据，重打包时跳过。

**词条顺序**：用本版 `bundle`、`pack-mdx` 或模板制词生成的 MDX，再用本版解包，会按打包输入顺序导出，包括同名词、空正文和穿插在正文之间的 `@@@LINK=`。目录输入先按文件路径排序，再按各文件内的词条顺序合并。自动补充的繁简跳转排在原有词条之后。解包统一导出 UTF-8、LF 换行、`</>` 分隔的 TXT。

查词索引仍按词头排序，同序词头保留相对顺序。工作台在 MDX 头写入 `MdxWorkbenchOrder="1"`，在记录区后写入压缩顺序表，不需要旁置文件。`inspect` 和解包会校验这张表。第三方阅读器通常按自己的索引展示，其他工具重打包可能丢弃顺序表。旧 AMB 词典按已有隐藏序号恢复正文，缺少序号的跳转排在后面；没有顺序信息的普通旧 MDX 按索引导出。

MDD 保留资源目录结构，重复路径另存。菜单 2、3 与模板制词按原始资源总量 **1536 MiB** 分卷，命令行 `pack-mdd` 默认不分卷。`--split-mib 1024` 生成 `书名.mdd`、`书名.1.mdd` 等，单个资源不拆分，实际卷大小还受索引和压缩影响。打开任一卷可发现同目录其他卷；缺号时会提示，请先检查各卷是否齐全。图片、音视频通常适合快速模式；`--compact` 用更多 CPU 换取较小体积。

## 模板、索引和 PDF 工具

以下命令同样只用一个 EXE。请指定新输出路径，避免覆盖旧成品。命令采用位置参数，指定 PDF 渲染的输出目录时也要提供 DPI。

| 菜单 | 命令 | 用途 |
|---|---|---|
| 10 | `prepare <PDF> [DPI] [输出目录]` 或 `prepare <PDG目录> [输出目录]` | 生成模板 A 的图片、目录和 `build.toml`；PDF 默认 300 DPI |
| 11 | `toc-to-index <toc_all.txt> [输出.txt]` | 层级目录转综合索引 |
| 12 | `merge <toc.txt> [index.txt] [输出.txt]` | 合并目录与索引，默认取同目录 `index.txt` |
| 13 | `expand <词头.txt> [最短词长] [输出.txt]` | 按标点拆词生成跳转表，最短默认 2 |
| 20 | `build <材料目录或build.toml> [输出目录]` | 使用 A、B、C、D 模板制词，生成 MDX、CSS 和可选 MDD |
| 30 | `restore <AMB的MDX或目录> [输出目录]` | 还原模板材料，目录中应只有一个 MDX |
| 31 | `to-pdf <材料目录或build.toml> [输出.pdf]` | 由图像词典材料还原 PDF |
| 32 | `index-to-toc <index_all.txt> [输出.txt]` | 综合索引转层级目录 |
| 41 | `extract-images <PDF> [输出目录]` | 提取独立嵌入图片，按对象去重 |
| 42 | `render <PDF> [DPI] [输出目录]` | 逐页渲染 PNG，默认 300 DPI |
| 43 | `images-to-pdf <图片目录> [输出.pdf]` | 按文件名自然排序合成 PDF |
| 44 | `bookmarks <PDF> [目录.txt] [输出.pdf]` | 省略目录则导出书签，提供目录则生成带书签的新 PDF |

### 从 PDF 制作词典

```powershell
.\MdxWorkbench.exe prepare .\图录.pdf 200 .\图录材料
.\MdxWorkbench.exe build .\图录材料 .\成品
.\MdxWorkbench.exe restore .\成品 .\还原材料
.\MdxWorkbench.exe to-pdf .\还原材料 .\重建.pdf
```

`prepare` 逐页渲染 PNG，读取书签生成 `toc.txt`，没有书签时用书名创建首页目录。未嵌入的中文字体优先回退到 Windows 系统字体（如微软雅黑、微軟正黑體、宋体）。`extract-images` 取出页面中独立的图片对象，原始 JPEG、JP2 流直接保存，其他图片解码为 PNG。要保留文字和版式请使用 `render`。`to-pdf` 从页面图像生成带目录的图片 PDF。

PDG 目录按文件名自然排序，支持直接存放的图片、图片改名的 `.pdg`，以及带 `HH` 文件头的 00H、02H 黑白页。可读取 `FreePic2Pdf.itf` 的书名和正文起始页，以及 `FreePic2Pdf_bkmk.txt` 的目录。已用合成 00H、02H 样本逐像素核对，真实书籍的编码变体和特殊页序仍需实书验证。遇到不支持的变体会报告文件名并取消本次输出。

### 模板材料

配置示例见 [build.toml](vendor/amb/lib/build.toml)。A 使用 `imgs` 和 `index.txt` 或 `toc.txt`，B 使用 `imgs` 和 `index_all.txt` 或 `toc_all.txt`，C 使用 `index.txt`，D 使用 `index_all.txt`。可选 `syns.txt` 和 `info.html`，文本模板的资源放在 `data`。默认生成 `书名_mdict`；传入材料目录时放在目录旁，传入配置文件时放在材料目录内。不要把成品目录放入 `imgs` 或 `data`。

- 索引每行用 Tab 分隔词头和页码（文本模板为正文）。综合索引的章名前加 `【L0】`、`【L1】` 等，空章节可以省略页码或正文。`syns.txt` 每行写 `别名<TAB>目标词头`。
- 图片按文件名自然排序。`body_start = 3` 表示第 3 张图为正文第 1 页，`-1` 指第 2 张图。`auto_split_columns = 2` 启用双栏，可用 `body_end_page` 指定截止页。
- 多卷在 `[global]` 设置 `multi_volume = true`，可加 `vol_names = ["上册", "下册"]`。图像模板在对应的 `[template.a]` 或 `[template.b]` 写 `body_start = [3, 2]`，图片分别放入 `imgs/vol_01`、`imgs/vol_02`。合并索引的 `[2]1` 表示第二卷正文第 1 页。
- A 可用 `toc_01.txt`、`toc_02.txt` 和分卷 `index_01.txt` 等；B、D 可用 `index_all_01.txt`、`index_all_02.txt`，卷内章节从 `【L0】` 开始。存在同类合并文件时优先读取合并文件。

菜单 30 识别含模板签名的 AMB 成品，普通词典用菜单 1。还原以可重新制词为目标：生成的跳转可能写入 `syns.txt`，纯文本可能保留模板生成的 `<p>` 标签。导入 PDF 书签时每行写 `标题<TAB>页码`，行首每个 Tab 表示深入一级，页码从 1 起。导出默认生成 `原名_toc.txt`，导入默认生成 `原名_bookmarked.pdf`。

## 格式与资源消耗

读取 MDict v1/v2 的 MDX、MDD，启用 LZO；写入未加密的 MDict v2，MDX 正文为 UTF-8、zlib 压缩。写入时保持单条记录不跨块，单条正文或资源上限 512 MiB。

MDX 打包顺序暂存正文，缓存词头排序键，通过只读内存映射分批并行压缩，超大词条单独流式写入。解包时，若词条已经按源顺序排列，可直接输出；需要重排时，缓存放在输出目录所在的磁盘。MDD 按块读写资源。词头、资源路径、排序索引和繁简去重集合会随条目数增加；模板生成和还原在内存中保留索引，PDF 合成在保存前保留各页图像流。处理大词典时，请为临时数据和成品同时预留空间。PDF 渲染逐页进行，单页上限为 1.2 亿像素，尺寸过大时请降低 DPI。

### 《日本国語大辞典 第二版》MDX 打包实测

2026-12-12，Windows 本机。输入为从原书解出的 933,746,655 字节 TXT，共 1,458,780 条，其中 961,124 条跳转。两个版本的 EXE、输入和每次的新输出都在 D 盘。用 `bundle` 默认选项，仅打包 MDX，不带 `data`，不额外生成繁简跳转。三组分别按旧版先、新版先、旧版先的顺序运行。计时从进程启动到退出，不含事后校验，未清空系统缓存。

| MdxWorkbench | 三轮（秒） | 中位数 | 成品字节数 |
|---|---|---:|---:|
| 本轮优化前 | 27.88 / 21.45 / 21.79 | 21.79 秒 | 195,107,592 |
| 保序与并行压缩版 | 5.36 / 5.23 / 4.04 | 5.23 秒 | 194,880,862 |

按未取整中位数计算，打包速度为原来的 **4.17 倍**，耗时减少 **76.0%**。两版保持 zlib 6 级和 14,823 个正文块。新版顺序表占 172,450 字节，整本仍比改前小 226,730 字节。新版三次成品 SHA-256 相同；用工作台解回的 TXT 与输入逐字节一致。用 `mdict-utils` 逐条读取两版 MDX，按物理顺序对词头、正文及其长度计算的 SHA-256 也一致。

### 《日本国語大辞典 第二版》解包实测

2026-12-12，Windows 本机。将原始 MDX（188,424,458 字节）和 MDD（513,773,595 字节）复制到 D 盘并核对 SHA-256。每次启动独立进程，将结果写入 D 盘新目录。原版 `AutoMdxBuilder.exe` 选择菜单 1，工作台使用 `unpack`。从进程启动计至退出，包含读写和 AMB 词条顺序还原，排除输入复制、事后比对和清理。原版与改前版交替运行，新版构建后单独运行，均未清空系统缓存。

| 程序 | MDX 三轮（秒） | MDD 三轮（秒） | 每轮两项合计的中位数 |
|---|---|---|---:|
| AutoMdxBuilder | 44.40 / 45.75 / 43.47 | 32.73 / 31.69 / 33.93 | 77.40 秒 |
| MdxWorkbench 改前 | 27.80 / 35.94 / 30.19 | 36.46 / 28.40 / 24.29 | 64.25 秒 |
| MdxWorkbench 新版 | 7.11 / 7.79 / 10.64 | 23.50 / 31.08 / 26.08 | 36.72 秒 |

每轮用未四舍五入的时间相加。该轮 MDX 测试使用缓冲写入和只读内存映射恢复 AMB 顺序，排序缓存当时放在 C 盘系统临时目录，约 891 MiB，操作结束后自动释放。MDD 仍按块顺序解包，单独读取并校验耗时 2.52 秒，实际导出还需创建和写入 23,731 个文件。

原版 TXT 使用 CRLF，工作台用 LF。统一换行后，包含 1,458,780 条记录（其中 961,124 条跳转）的完整 TXT 的 SHA-256 相同。MDD 对照原版 `data` 与工作台的资源目录，排除 `_MdxWorkbench` 报告，23,731 个文件的相对路径和逐文件 SHA-256 全部一致，共 534,883,904 字节。

### 历史测速口径

旧版 Windows 测试中，166.8 MB、2,228 项样本的 zlib 打包用时为 4.25 秒，`mdict-utils` 为 6.74 秒；1.29 GB、2,756 项样本分别为 33.27 秒和 35.60 秒。对应约 1.59 倍和 1.07 倍，后者仅测一轮。旧报告中的 13.5 倍与 22.7 倍比较了免压缩与 zlib 两种不同策略。

另一次旧版对照将两边资源块都设为不压缩、保留索引压缩。166.8 MB 样本预热后交替测五轮，中位数为 0.4482 秒与 1.3386 秒，约 2.99 倍；解包路径和 SHA-256 一致。对照使用定制的 `mdict-utils` 库调用，不是默认 CLI。这些数据仅用于解释旧测试，不代表当前发布版性能。

## 构建

使用 Rust 1.97 或更新版本，在本目录执行。Windows x64 MSVC 构建会读取 `.cargo/config.toml`，静态链接运行库。首次获取依赖后可为 Cargo 命令追加 `--offline`。

```powershell
cargo clippy --release --all-targets --locked -- -D warnings
cargo test --release --locked
cargo build --release --locked
Copy-Item target\release\mdx-workbench.exe .\MdxWorkbench.exe
```

Rust 模板实现位于 `src/amb.rs` 和 `src/amb/`，PDF、PDG 入口分别在 `src/pdf.rs` 和 `src/pdg.rs`。构建时需要 `vendor/mdictlib` 解析器及 `vendor/amb/lib` 中的 CSS 和配置样板。内嵌转换库及词库说明见 [OpenCC-NOTICES.md](vendor/OpenCC-NOTICES.md)。

## 许可与致谢

MdxWorkbench 源码采用 [MIT 许可证](LICENSE)。仓库内的第三方组件保留各自的许可：

- [mdictlib 0.2.8](https://github.com/lonelam/mdictlib/tree/520410ab2d4dc32b05030519f03e564b46ac80ca)（[MIT](vendor/mdictlib/LICENSE)）：本项目使用了修改版解析器，支持读取记录区之后的词条顺序表和按块读取 MDD。
- AutoMdxBuilder（[MIT](vendor/amb/LICENSE)）：沿用其模板样式和配置样例。
- [opencc-fmmseg](https://crates.io/crates/opencc-fmmseg)（[MIT](vendor/OpenCC-LICENSE)）及 OpenCC 词库（[Apache-2.0](vendor/OpenCC-DICTIONARIES-LICENSE)）：提供简繁转换和地区用词转换。
