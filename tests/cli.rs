use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT_TEMP_FILE: AtomicUsize = AtomicUsize::new(0);

struct TempSource {
    path: PathBuf,
}

impl TempSource {
    fn new(source: &str) -> Self {
        let sequence = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ranyu-cli-test-{}-{sequence}.ranyu",
            std::process::id()
        ));
        fs::write(&path, source).expect("应能写入临时然语源码");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempSource {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn ranyu() -> Command {
    Command::new(env!("CARGO_BIN_EXE_ranyu"))
}

fn run_with_input(arguments: &[&str], input: &str) -> Output {
    let mut child = ranyu()
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("应能启动然语命令行程序");
    child
        .stdin
        .take()
        .expect("标准输入应已建立管道")
        .write_all(input.as_bytes())
        .expect("应能写入然语命令行程序的标准输入");
    child.wait_with_output().expect("应能等待然语程序退出")
}

#[test]
fn help_lists_the_main_commands() {
    let output = ranyu().arg("--help").output().expect("应能显示帮助");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("帮助应为 UTF-8");
    assert!(stdout.contains("ranyu run <源文件>"));
    assert!(stdout.contains("ranyu repl"));
    assert!(stdout.contains("ranyu format"));
    assert!(output.stderr.is_empty());
}

#[test]
fn run_executes_a_source_file() {
    let source = TempSource::new("输出“命令行测试通过”。\n");
    let output = ranyu()
        .arg("run")
        .arg(source.path())
        .output()
        .expect("应能运行然语源码");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).expect("程序输出应为 UTF-8"),
        "命令行测试通过"
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn run_reports_source_diagnostics() {
    let source = TempSource::new("输出不存在。\n");
    let output = ranyu()
        .arg("run")
        .arg(source.path())
        .output()
        .expect("应能运行并诊断错误源码");

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).expect("诊断应为 UTF-8");
    assert!(stderr.contains(&source.path().to_string_lossy().into_owned()));
    assert!(stderr.contains("尚未声明"));
}

#[test]
fn repl_accepts_piped_input() {
    let output = run_with_input(&["repl"], "输出“交互测试通过”。\n结束程序。\n");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("REPL 输出应为 UTF-8");
    assert!(stdout.contains(&format!(
        "然语 {}（语言规范 {}）",
        env!("CARGO_PKG_VERSION"),
        ranyu::LANGUAGE_SPEC_VERSION
    )));
    assert!(stdout.contains("然> 交互测试通过"));
    assert!(output.stderr.is_empty());
}
