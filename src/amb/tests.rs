use super::*;
use mdictlib::MdxFile;

#[test]
fn restore_repairs_only_unresolved_chapter_targets() -> AppResult<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path();
    fs::write(
        src.join("build.toml"),
        r#"
        [global]
        name = "旧版"
        name_abbr = "ABC"
        templ_choice = "D"
    "#,
    )?;
    fs::write(
        src.join("index_all.txt"),
        "【L0】发展\t\n【L0】软件\t\n软件\t独立词义\n",
    )?;
    fs::write(src.join("syns.txt"), "發展\t发展\n軟件\t软件\n")?;
    let out = src.join("dict");
    let restored = src.join("materials");
    build(src, Some(out.clone()))?;
    restore(&out, Some(restored.clone()))?;
    let aliases = text(&restored.join("syns.txt"))?;
    assert!(aliases.lines().any(|s| s == "發展\tABC_发展"));
    assert!(aliases.lines().any(|s| s == "軟件\t软件"));
    Ok(())
}

#[test]
fn image_navigation_and_negative_pages_survive_rebuild() -> AppResult<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path();
    let imgs = src.join("imgs");
    fs::create_dir(&imgs)?;
    for n in 1..=3 {
        image::GrayImage::new(2, 2).save(imgs.join(format!("{n}.png")))?;
    }
    fs::write(
        src.join("build.toml"),
        r#"
        [global]
        name = "图典"
        name_abbr = "ABC"
        templ_choice = "A"
        simp_trad_flg = true
        [template.a]
        body_start = 2
        auto_split_columns = 2
        navi_items = [{a="首章",ref="发展"}]
    "#,
    )?;
    let toc = "发展\t1\n\t前言\t1\n附录\t2\n\t前言\t2\n";
    fs::write(src.join("toc.txt"), toc)?;
    fs::write(src.join("index.txt"), "封面\t-1\n正文\t1\n")?;
    fs::write(src.join("syns.txt"), "\u{feff}\n")?;
    assert!(build(src, Some(imgs.join("sub/out"))).is_err());
    assert!(!imgs.join("sub").exists());
    let first = src.join("first");
    let restored = src.join("restored");
    let second = src.join("second");
    build(src, Some(first.clone()))?;
    restore(&first, Some(restored.clone()))?;
    assert_eq!(text(&restored.join("toc.txt"))?, toc);
    assert_eq!(Book::load(&restored)?.options.navi_items.len(), 1);
    build(&restored, Some(second.clone()))?;
    for dir in [first, second] {
        let dict = MdxFile::open(dir.join("图典.mdx"))?;
        let body = |key| dict.lookup(key).unwrap().unwrap().text().to_owned();
        assert_eq!(body("封面"), "@@@LINK=ABC_A000001");
        assert_eq!(body("發展"), "@@@LINK=ABC_发展");
        assert_eq!(body("ABC_前言"), "@@@LINK=ABC_B000001");
        assert_eq!(body("ABC_前言_2"), "@@@LINK=ABC_B000002");
        assert!(!body("ABC_A000001").contains("class=\"left\""));
        assert!(body("ABC_B000001").contains("class=\"left\""));
        assert!(!body("ABC_B000002").contains("class=\"left\""));
        assert_eq!(body("ABC_B000001").matches(">首章</a>").count(), 2);
    }
    Ok(())
}

#[test]
fn text_volumes_restore_inner_levels_and_page_like_headwords() -> AppResult<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path();
    fs::write(
        src.join("build.toml"),
        r#"
        [global]
        name = "文典"
        name_abbr = "ABC"
        templ_choice = "D"
        multi_volume = true
        vol_names = ["上册", "下册"]
    "#,
    )?;
    fs::write(
        src.join("index_all_01.txt"),
        "【L0】甲\t\nABC_B-00001\t词义\n",
    )?;
    fs::write(
        src.join("index_all_02.txt"),
        "【L0】乙\t\n【L1】丙\t\n例词\t释义\n",
    )?;
    let out = src.join("dict");
    let restored = src.join("materials");
    build(src, Some(out.clone()))?;
    restore(&out, Some(restored.clone()))?;
    assert_eq!(Book::load(&restored)?.names, ["上册", "下册"]);
    assert!(text(&restored.join("index_all_01.txt"))?.contains("ABC_B-00001\t<p>词义</p>"));
    assert!(text(&restored.join("index_all_02.txt"))?.starts_with("【L0】乙\t\n【L1】丙\t\n"));
    build(&restored, Some(src.join("rebuilt")))?;
    Ok(())
}

#[test]
fn empty_root_does_not_create_an_unreadable_volume() -> AppResult<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path();
    fs::write(
        src.join("build.toml"),
        r#"
        [global]
        name = "合卷"
        name_abbr = "ABC"
        templ_choice = "D"
        multi_volume = true
        vol_names = ["上", "下"]
    "#,
    )?;
    fs::write(
        src.join("index_all.txt"),
        "【L0】上\t\n【L0】下\t\n词\t释义\n",
    )?;
    let out = src.join("dict");
    let restored = src.join("materials");
    build(src, Some(out.clone()))?;
    restore(&out, Some(restored.clone()))?;
    assert!(restored.join("index_all.txt").is_file());
    assert!(!restored.join("index_all_01.txt").exists());
    build(&restored, Some(src.join("rebuilt")))?;
    Ok(())
}
