use std::{
    env, fs,
    io::{self, Write},
    process::{self, ExitCode},
};

fn main() -> ExitCode {
    let mut arguments = env::args_os();
    let executable = arguments.next().unwrap_or_default();
    let Some(file) = arguments.next() else {
        eprintln!("用法：{} <源码.ranyu>", executable.to_string_lossy());
        return ExitCode::from(2);
    };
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
    match ranyu::run(file_name, &source) {
        Ok(result) => {
            let mut stdout = io::stdout().lock();
            if let Err(error) = stdout
                .write_all(result.output.as_bytes())
                .and_then(|()| stdout.flush())
            {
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
