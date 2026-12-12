mod amb;
mod chinese;
mod format;
mod index;
mod native;
mod order;
mod pack;
mod pdf;
mod pdg;
mod unpack;

use native::run as tools;
use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

type AppResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const ORDER_TAG: &str = "<div class=\"entry-id\" style=\"display:none;\">";

fn is_amb(description: &str) -> bool {
    description.contains(", built with AutoMdxBuilder ")
        || description.contains(", packed with AutoMdxBuilder ")
}

fn main() {
    if let Err(error) = run() {
        eprintln!();
        eprintln!("操作失败：{error}");
        std::process::exit(1);
    }
}

fn run() -> AppResult<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        return interactive();
    }
    if let [arg] = args.as_slice() {
        let input = normalize_drag_path(arg);
        let result = if input
            .file_name()
            .is_some_and(|f| f.eq_ignore_ascii_case("build.toml"))
        {
            tools(&["build".into(), input.display().to_string()])
        } else if input
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mdx") || ext.eq_ignore_ascii_case("mdd"))
        {
            unpack::unpack(&input, None)
        } else {
            return run_command(&args);
        };
        if io::stdin().is_terminal() && io::stdout().is_terminal() {
            report_result(result);
            return interactive();
        }
        return result;
    }
    run_command(&args)
}

fn run_command(args: &[String]) -> AppResult<()> {
    match args[0].as_str() {
        "inspect" | "检查" => {
            let input = require_path(args, 1, "请提供要检查的 MDX/MDD 路径")?;
            unpack::inspect(&input)
        }
        "unpack" | "extract" | "解包" => {
            let input = require_path(args, 1, "请提供要解包的 MDX/MDD 路径")?;
            let output = args.get(2).map(PathBuf::from);
            unpack::unpack(&input, output.as_deref())
        }
        "pack-mdx" | "打包mdx" => {
            let source = require_path(args, 1, "请提供 MDX 文本源文件或目录")?;
            let output = require_path(args, 2, "请提供输出 .mdx 路径")?;
            let mut description = String::new();
            let mut simp_trad = false;
            let mut options = args[3..].iter();
            while let Some(option) = options.next() {
                match option.as_str() {
                    "--info" => {
                        description =
                            std::fs::read_to_string(options.next().ok_or("请指定说明文件")?)?
                    }
                    "--simp-trad" => simp_trad = true,
                    _ => return Err(format!("未知 MDX 打包选项：{option}").into()),
                }
            }
            pack::pack_mdx_with_options(&source, &output, &description, simp_trad)
        }
        "pack-mdd" | "打包mdd" => {
            let source = require_path(args, 1, "请提供 MDD 资源目录")?;
            let output = require_path(args, 2, "请提供输出 .mdd 路径")?;
            let mut compact = false;
            let mut bytes = u64::MAX;
            let mut options = args[3..].iter();
            while let Some(option) = options.next() {
                match option.as_str() {
                    "--compact" => compact = true,
                    "--split-mib" => {
                        bytes = options
                            .next()
                            .and_then(|s| s.parse::<u64>().ok())
                            .and_then(|n| n.checked_mul(1024 * 1024))
                            .filter(|n| *n > 0)
                            .ok_or("分卷大小应为正整数 MiB")?
                    }
                    _ => return Err(format!("未知 MDD 打包选项：{option}").into()),
                }
            }
            pack::pack_mdd(&source, &output, compact, bytes)
        }
        "convert" | "opencc" => {
            let source = require_path(args, 1, "请提供 UTF-8 文本")?;
            chinese::convert(
                &source,
                args.get(2).ok_or("请指定转换方向，例如 s2t")?,
                args.get(3).map(Path::new),
            )
        }
        "relinks" => chinese::relinks(
            &require_path(args, 1, "请提供词头文件")?,
            &require_path(args, 2, "请提供输出文件")?,
        ),
        "bundle" => {
            let source = require_path(args, 1, "请提供 TXT 文件")?;
            let mut output = None;
            let mut simp_trad = false;
            for arg in &args[2..] {
                if arg == "--simp-trad" {
                    simp_trad = true;
                } else if output.is_none() && !arg.starts_with("--") {
                    output = Some(normalize_drag_path(arg));
                } else {
                    return Err(format!("无法识别的打包参数：{arg}").into());
                }
            }
            let output = output.unwrap_or_else(|| source.with_extension("mdx"));
            pack::bundle(&source, &output, simp_trad)
        }
        "build" | "restore" | "prepare" | "toc-to-index" | "index-to-toc" | "merge" | "expand"
        | "to-pdf" | "extract-images" | "render" | "images-to-pdf" | "bookmarks" => tools(args),
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => Err(format!("未知命令 `{other}`，运行 `MdxWorkbench.exe help` 查看用法").into()),
    }
}

fn read_prompt(message: &str) -> io::Result<Option<String>> {
    print!("{message}");
    io::stdout().flush()?;
    let mut value = String::new();
    if io::stdin().read_line(&mut value)? == 0 {
        return Ok(None);
    }
    Ok(Some(value.trim().to_string()))
}

fn prompt(message: &str) -> AppResult<String> {
    read_prompt(message)?.ok_or_else(|| "输入已结束，本次操作已取消".into())
}

fn report_result(result: AppResult<()>) {
    if let Err(error) = result {
        eprintln!("\n操作失败：{error}");
    }
    println!();
}

fn interactive() -> AppResult<()> {
    loop {
        println!(
            "MdxWorkbench  ·  词典工作台\n
 1  解包 MDX / MDD           2  TXT 打包词典（含 data、info.html）
 3  资源目录打包 MDD         4  检查词典及数据校验和

10  PDF / PDG 生成材料      11  toc_all 转 index_all
12  合并目录和索引          13  拆分词头扩充索引
14  繁简转换                20  从 build.toml 制作词典（A / B / C / D）
30  还原 AMB 原材料         31  原材料还原 PDF
32  index_all 转 toc_all

41  提取 PDF 内嵌图片       42  逐页渲染 PDF
43  图片合成 PDF            44  导出或导入 PDF 书签
 0  退出\n"
        );
        let Some(choice) = read_prompt("请选择（0 退出）：")? else {
            return Ok(());
        };
        match choice.as_str() {
            "0" => return Ok(()),
            "" => continue,
            choice => report_result(run_menu_choice(choice)),
        }
    }
}

fn run_menu_choice(choice: &str) -> AppResult<()> {
    match choice {
        "1" => {
            let input = ask_path("把 MDX/MDD 文件拖到这里，或粘贴路径：")?;
            unpack::unpack(&input, None)
        }
        "2" => {
            let source = ask_path("拖入 TXT 文件或目录：")?;
            let output = ask_output("输出 .mdx 路径（回车使用默认名）：", &source, "mdx")?;
            let simp_trad = match prompt("自动补充繁简跳转？[y/N]：")?.to_lowercase().as_str()
            {
                "y" | "yes" | "是" | "1" => true,
                "" | "n" | "no" | "否" | "0" => false,
                _ => return Err("请输入 y 或 n".into()),
            };
            if source.is_dir() {
                pack::pack_mdx_with_options(&source, &output, "", simp_trad)
            } else {
                pack::bundle(&source, &output, simp_trad)
            }
        }
        "3" => {
            let source = ask_path("拖入资源目录：")?;
            let output = ask_output("输出 .mdd 路径（回车使用默认名）：", &source, "mdd")?;
            let compact = match prompt("1 快速（默认） / 2 紧凑：")?.as_str() {
                "" | "1" => false,
                "2" => true,
                _ => return Err("请选择 1 或 2".into()),
            };
            pack::pack_mdd(&source, &output, compact, pack::DEFAULT_VOLUME_BYTES)
        }
        "4" => {
            let input = ask_path("把 MDX/MDD 文件拖到这里，或粘贴路径：")?;
            unpack::inspect(&input)
        }
        "14" => {
            let source = ask_path("拖入 UTF-8 文本：")?;
            let mode =
                prompt("T 转繁体 / S 转简体，也可输入 s2tw、s2twp、tw2s、tw2sp、s2hk、hk2s：")?;
            chinese::convert(&source, &mode, None)
        }
        _ => tool_menu(choice),
    }
}

fn tool_menu(choice: &str) -> AppResult<()> {
    let (command, question) = match choice {
        "10" => ("prepare", "拖入 PDF 或 PDG 文件夹："),
        "11" => ("toc-to-index", "拖入 toc_all.txt："),
        "12" => ("merge", "拖入 toc.txt："),
        "13" => ("expand", "拖入词头列表（每行一个）："),
        "20" => ("build", "拖入材料目录或 build.toml："),
        "30" => ("restore", "拖入 AMB 词典目录或 MDX："),
        "31" => ("to-pdf", "拖入材料目录或 build.toml："),
        "32" => ("index-to-toc", "拖入 index_all.txt："),
        "41" => ("extract-images", "拖入 PDF："),
        "42" => ("render", "拖入 PDF："),
        "43" => ("images-to-pdf", "拖入图片目录："),
        "44" => ("bookmarks", "拖入 PDF："),
        _ => return Err("请选择菜单中的编号".into()),
    };
    let mut args = vec![command.into(), ask_path(question)?.display().to_string()];
    match choice {
        "12" => args.push(ask_path("拖入 index.txt：")?.display().to_string()),
        "13" | "42" => {
            let value = prompt(if choice == "13" {
                "最短词长（默认 2）："
            } else {
                "渲染 DPI（默认 300）："
            })?;
            if !value.is_empty() {
                args.push(value);
            }
        }
        "44" => {
            let toc = prompt("导出书签请回车，导入请拖入目录文本：")?;
            if !toc.is_empty() {
                args.push(normalize_drag_path(&toc).display().to_string());
            }
        }
        _ => {}
    }
    tools(&args)
}

fn ask_path(message: &str) -> AppResult<PathBuf> {
    let path = normalize_drag_path(&prompt(message)?);
    if path.as_os_str().is_empty() {
        return Err("路径不能为空".into());
    }
    Ok(path)
}

fn ask_output(message: &str, source: &Path, extension: &str) -> AppResult<PathBuf> {
    let value = normalize_drag_path(&prompt(message)?);
    if !value.as_os_str().is_empty() {
        return Ok(value);
    }

    let base = if source.is_dir() {
        source.file_name().unwrap_or_default()
    } else {
        source.file_stem().unwrap_or_default()
    };
    let mut output = source.to_path_buf();
    output.set_file_name(format!("{}.{}", base.to_string_lossy(), extension));
    Ok(output)
}

fn require_path(args: &[String], index: usize, message: &str) -> AppResult<PathBuf> {
    args.get(index)
        .map(|value| normalize_drag_path(value))
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| message.into())
}

fn normalize_drag_path(value: &str) -> PathBuf {
    let mut value = value.trim();
    if let Some(first_line) = value.lines().next() {
        value = first_line.trim();
    }
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        if (bytes[0] == b'"' && bytes[value.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'')
        {
            value = &value[1..value.len() - 1];
        }
    }
    PathBuf::from(value.trim())
}

fn print_help() {
    println!(
        "用法：MdxWorkbench.exe <命令> [参数]，不带参数进入中文向导。
  inspect <文件>         检查格式、版本、编码与条目数
  unpack <文件> [目录]   解包 MDX/MDD
  pack-mdx <源> <输出> [--info info.html] [--simp-trad]
  pack-mdd <目录> <输出> [--compact] [--split-mib 大小]
  bundle <源.txt> [输出.mdx] [--simp-trad]
  build <材料目录或 build.toml> [输出目录]
  restore <AMB 词典或目录> [输出目录]
  convert <源.txt> <s2t|t2s|s2tw|tw2s|s2twp|tw2sp|s2hk|hk2s> [输出]
  relinks <每行一个词头的文本> <跳转源文件>
  prepare <PDF> [DPI] [输出目录]（默认 300 DPI）
  prepare <PDG目录> [输出目录]
  toc-to-index <toc_all.txt> [输出.txt]
  index-to-toc <index_all.txt> [输出.txt]
  merge <toc.txt> [index.txt] [输出.txt]
  expand <词头.txt> [最短词长] [输出.txt]（默认 2）
  to-pdf <图像材料目录或 build.toml> [输出.pdf]
  extract-images <PDF> [输出目录]
  render <PDF> [DPI] [输出目录]（默认 300 DPI）
  images-to-pdf <图片目录> [输出.pdf]
  bookmarks <PDF> [目录.txt] [输出.pdf]（省略目录则导出书签）

源路径可以直接从资源管理器拖入控制台。"
    );
}
