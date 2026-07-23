use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, IsTerminal, Write},
    process::{self, ExitCode},
};

fn main() -> ExitCode {
    let mut arguments = env::args_os();
    let _executable = arguments.next();
    let Some(command) = arguments.next() else {
        print_usage();
        return ExitCode::from(2);
    };

    if matches!(command.to_str(), Some("-h" | "--help")) {
        print_usage();
        return ExitCode::SUCCESS;
    }

    if command == "run" {
        return run_command(arguments);
    }

    if command == "repl" {
        return repl_command(arguments);
    }

    if command == "format" {
        return format_files(arguments).unwrap_or_else(|message| {
            eprintln!("{message}");
            ExitCode::from(2)
        });
    }

    eprintln!("未知子命令：{}", command.to_string_lossy());
    print_usage();
    ExitCode::from(2)
}

fn print_usage() {
    println!(
        "然语（RanYu）—— 一门自然的中文编程语言，让逻辑清楚表达即程序

当前版本：{pkg}（遵循语言规范 {lang}）

用法：
  ranyu run <源文件>                运行然语程序
  ranyu repl                        启动交互式解释器
  ranyu format [选项] <源文件>...   格式化然语源文件
  ranyu -h, --help                  显示此帮助信息

使用“ranyu format --help”查看格式化子命令的详细选项。",
        pkg = env!("CARGO_PKG_VERSION"),
        lang = ranyu::LANGUAGE_SPEC_VERSION
    );
}

fn repl_command(mut arguments: impl Iterator<Item = OsString>) -> ExitCode {
    if let Some(argument) = arguments.next() {
        if matches!(argument.to_str(), Some("-h" | "--help")) && arguments.next().is_none() {
            println!(
                "用法：ranyu repl\n\n\
                 以中文句号“。”结束的源码按回车解析执行。\n\
                 尚未以句号结束时会显示续行提示符。\n\
                 函数头后可输入函数体，空行则确认仅声明函数。\n\
                 主提示符下可直接输入标识符，查看类型、值或函数实现。\n\
                 空行结束其他未完成的多行输入；EOF（通常为 Ctrl-D）退出。\n\
                 左右方向键移动光标，上下方向键浏览本次会话历史。\n\
                 Ctrl-C 清除当前未完成的输入。\n\
                 “结束程序”结束当前 REPL。"
            );
            return ExitCode::SUCCESS;
        }
        eprintln!("用法：ranyu repl");
        return ExitCode::from(2);
    }

    println!(
        "然语 {pkg}（语言规范 {lang}）\n\
         输入以中文句号“。”结束的完整源码后按回车执行；使用“结束程序。”或 Ctrl-D 退出。",
        pkg = env!("CARGO_PKG_VERSION"),
        lang = ranyu::LANGUAGE_SPEC_VERSION,
    );
    let result = if io::stdin().is_terminal() {
        ranyu::repl::run_terminal()
    } else {
        let stdin = io::stdin();
        let mut input = stdin.lock();
        let stdout = io::stdout();
        let mut output = stdout.lock();
        let stderr = io::stderr();
        let mut errors = stderr.lock();
        ranyu::repl::run(&mut input, &mut output, &mut errors)
    };
    match result {
        Ok(result) if result.exit_code == 0 => ExitCode::SUCCESS,
        Ok(result) => process::exit(result.exit_code),
        Err(error) => {
            eprintln!("REPL 输入输出错误：{error}");
            ExitCode::from(1)
        }
    }
}

fn print_format_usage() {
    println!(
        "然语（RanYu）代码格式化

当前版本：{pkg}（遵循语言规范 {lang}）

用法：ranyu format [选项] <源码.ranyu>...

选项：
  -w, --width N   设置每行基本字数，默认50；中文计1，ASCII字符计0.5
      --no-indent 不添加四空格段首缩进
      --check     只检查而不修改文件；发现需格式化的文件时返回退出码1
  -v, --verbose   逐个报告每个文件的处理结果
  -h, --help      显示此帮助信息",
        pkg = env!("CARGO_PKG_VERSION"),
        lang = ranyu::LANGUAGE_SPEC_VERSION,
    );
}

const FORMAT_USAGE: &str =
    "用法：ranyu format [-w N|--width N] [--no-indent] [-v|--verbose] [--check] <源码.ranyu>...";

fn run_command(mut arguments: impl Iterator<Item = OsString>) -> ExitCode {
    let Some(file) = arguments.next() else {
        eprintln!("用法：ranyu run <源码.ranyu>");
        return ExitCode::from(2);
    };
    if matches!(file.to_str(), Some("-h" | "--help")) {
        println!("用法：ranyu run <源码.ranyu>");
        return ExitCode::SUCCESS;
    }
    run_file(file, arguments)
}

fn run_file(file: OsString, mut arguments: impl Iterator<Item = OsString>) -> ExitCode {
    if arguments.next().is_some() {
        eprintln!("错误：一次只能执行一个源文件");
        return ExitCode::from(2);
    }

    let source = match fs::read_to_string(&file) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("无法读取“{}”：{error}", file.to_string_lossy());
            return ExitCode::from(2);
        }
    };
    let file_name = file.to_string_lossy().into_owned();
    let stdin = io::stdin();
    let mut stdin = stdin.lock();
    let stdout = io::stdout();
    let mut stdout = stdout.lock();
    match ranyu::run_with_io(file_name, &source, &mut stdin, &mut stdout) {
        Ok(result) => {
            if let Err(error) = stdout.flush() {
                eprintln!("无法写入标准输出：{error}");
                return ExitCode::from(1);
            }
            drop(stdout);
            if result.exit_code == 0 {
                ExitCode::SUCCESS
            } else {
                process::exit(result.exit_code);
            }
        }
        Err(diagnostics) => {
            for diagnostic in diagnostics {
                eprintln!("{diagnostic}");
            }
            ExitCode::from(1)
        }
    }
}

fn format_files(arguments: impl Iterator<Item = OsString>) -> Result<ExitCode, String> {
    use ranyu::formatter::{FormatOptions, format_source};

    let mut width = FormatOptions::default().width;
    let mut no_indent = false;
    let mut check = false;
    let mut verbose = false;
    let mut files = Vec::new();
    let mut arguments = arguments.peekable();

    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("-w" | "--width") => {
                let value = arguments
                    .next()
                    .ok_or_else(|| "--width 后需要正整数".to_owned())?;
                width = value
                    .to_str()
                    .ok_or_else(|| "格式化宽度必须是 UTF-8 正整数".to_owned())?
                    .parse::<usize>()
                    .map_err(|_| "格式化宽度必须是正整数".to_owned())?;
                if width == 0 {
                    return Err("格式化宽度必须大于0".to_owned());
                }
            }
            Some("--check") => check = true,
            Some("--no-indent") => no_indent = true,
            Some("-v" | "--verbose") => verbose = true,
            Some("-h" | "--help") => {
                print_format_usage();
                return Ok(ExitCode::SUCCESS);
            }
            Some(option) if option.starts_with('-') => {
                return Err(format!("未知选项：{option}"));
            }
            _ => files.push(argument),
        }
    }

    if files.is_empty() {
        return Err(FORMAT_USAGE.to_owned());
    }

    let mut changed = 0usize;
    let mut unchanged = 0usize;
    for file in files {
        let source = fs::read_to_string(&file)
            .map_err(|error| format!("无法读取“{}”：{error}", file.to_string_lossy()))?;
        let name = file.to_string_lossy().into_owned();
        let formatted = format_source(name.clone(), &source, FormatOptions { width, no_indent })
            .map_err(|diagnostics| {
                diagnostics
                    .into_iter()
                    .map(|diagnostic| diagnostic.to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            })?;
        if formatted != source {
            changed += 1;
            if check {
                if verbose {
                    println!("需要格式化：{name}");
                }
            } else {
                fs::write(&file, formatted)
                    .map_err(|error| format!("无法写入“{name}”：{error}"))?;
                if verbose {
                    println!("已格式化：{name}");
                }
            }
        } else {
            unchanged += 1;
            if verbose {
                println!("已符合格式：{name}");
            }
        }
    }

    if check {
        println!("{changed}个文件需要格式化，{unchanged}个文件已符合格式。");
    } else {
        println!("已格式化{changed}个文件，{unchanged}个文件已符合格式。");
    }

    Ok(if check && changed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}
