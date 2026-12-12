use std::io::Write;
use std::process::{Command, Stdio};

const EXE: &str = env!("CARGO_BIN_EXE_mdx-workbench");

#[test]
fn menu_recovers_from_errors_and_runs_multiple_jobs_until_zero() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("demo.txt");
    std::fs::write(
        &source,
        "测试\n释义\n</>\n别名\n@@@LINK=测试\n</>\n一\n正文\n</>\n",
    )
    .unwrap();
    let mut child = Command::new(EXE)
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"\n99\n1\nmissing.mdx\n2\ndemo.txt\n\nn\n1\ndemo.mdx\n0\n1\ndemo.mdx\n")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    let errors = String::from_utf8(result.stderr).unwrap();
    assert!(result.status.success(), "{errors}");
    assert!(errors.contains("请选择菜单中的编号"));
    assert!(errors.contains("missing.mdx"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("demo_unpacked/demo.txt")).unwrap(),
        std::fs::read_to_string(source).unwrap()
    );
    assert!(!dir.path().join("demo_unpacked_2").exists());
}

#[test]
fn explicit_command_returns_failure_without_entering_menu() {
    let result = Command::new(EXE)
        .args(["unpack", "missing.mdx"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!String::from_utf8(result.stdout).unwrap().contains("请选择"));
}
