use std::env;
use std::fs;
use std::io::{IsTerminal, Write};
use std::process::ExitCode;

use orin_lang::{Arity, ErrorKind, Interpreter, Lexer, OrinError, Value, Vm};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, message)) => {
            eprintln!("{message}");
            ExitCode::from(code)
        }
    }
}

fn run(args: &[String]) -> Result<(), (u8, String)> {
    let Some(command) = args.first().map(String::as_str) else {
        print_help();
        return Ok(());
    };

    match command {
        "-h" | "--help" | "help" => {
            print_help();
            Ok(())
        }
        "-V" | "--version" => {
            println!("{}", orin_lang::about());
            Ok(())
        }
        "tokens" => {
            let Some(path) = args.get(1) else {
                return Err((2, "usage: orin tokens <file>".into()));
            };
            let (source, display_name) = read_source(path)?;
            let tokens = Lexer::new(&source, &display_name)
                .tokenize()
                .map_err(|err| (1, err.render(&source)))?;
            print_tokens(&source, &tokens);
            Ok(())
        }
        "check" => {
            let Some(path) = args.get(1) else {
                return Err((2, "usage: orin check <file>".into()));
            };
            let (source, display_name) = read_source(path)?;
            let ast =
                orin_lang::parse(&source, &display_name).map_err(|err| (1, err.render(&source)))?;
            println!("ok: {} statement(s)", ast.len());
            Ok(())
        }
        "ast" => {
            let debug = args.iter().any(|arg| arg == "--debug");
            let Some(path) = args.iter().skip(1).find(|arg| !arg.starts_with("--")) else {
                return Err((2, "usage: orin ast [--debug] <file>".into()));
            };
            let (source, display_name) = read_source(path)?;
            let ast =
                orin_lang::parse(&source, &display_name).map_err(|err| (1, err.render(&source)))?;
            if debug {
                println!("{ast:#?}");
            } else {
                print!("{}", orin_lang::ast::pretty_program(&ast));
            }
            Ok(())
        }
        "run" => {
            let mut max_steps = None;
            let mut allow_io = true;
            let mut use_vm = false;
            let mut path: Option<&str> = None;
            let mut script_args: Vec<String> = Vec::new();
            let mut rest = args.iter().skip(1).peekable();
            while let Some(arg) = rest.next() {
                if path.is_some() {
                    script_args.push(arg.clone());
                    continue;
                }
                if arg == "--max-steps" {
                    let Some(value) = rest.next() else {
                        return Err((2, "--max-steps needs a number".into()));
                    };
                    let value = value
                        .parse::<u64>()
                        .map_err(|_| (2, format!("invalid step limit `{value}`")))?;
                    max_steps = Some(value);
                } else if arg == "--no-io" {
                    allow_io = false;
                } else if arg == "--vm" {
                    use_vm = true;
                } else if arg.starts_with("--") {
                    return Err((2, format!("unknown option `{arg}`")));
                } else {
                    path = Some(arg);
                }
            }
            let Some(path) = path else {
                return Err((
                    2,
                    "usage: orin run [--max-steps N] [--no-io] <file> [args...]".into(),
                ));
            };
            let (source, display_name) = read_source(path)?;
            if use_vm {
                let interpreter = cli_interpreter(script_args, allow_io);
                let mut vm = Vm::new(interpreter);
                if let Some(limit) = max_steps {
                    vm.interpreter_mut().set_max_steps(limit);
                }
                match vm.eval(&source, &display_name) {
                    Ok(_) => Ok(()),
                    Err(err) => Err((1, vm.render_error(&err))),
                }
            } else {
                let mut interpreter = cli_interpreter(script_args, allow_io);
                if let Some(limit) = max_steps {
                    interpreter.set_max_steps(limit);
                }
                match interpreter.eval(&source, &display_name) {
                    Ok(_) => Ok(()),
                    Err(err) => Err((1, interpreter.render_error(&err))),
                }
            }
        }
        "repl" => {
            run_repl()?;
            Ok(())
        }
        "disasm" => {
            let Some(path) = args.get(1) else {
                return Err((2, "usage: orin disasm <file>".into()));
            };
            let (source, display_name) = read_source(path)?;
            match orin_lang::disassemble(&source, &display_name) {
                Ok(text) => {
                    print!("{text}");
                    Ok(())
                }
                Err(err) => Err((1, err.render(&source))),
            }
        }
        other => Err((2, format!("unknown command `{other}`\n\n{}", help_text()))),
    }
}

fn read_source(path: &str) -> Result<(String, String), (u8, String)> {
    let source =
        fs::read_to_string(path).map_err(|err| (1, format!("failed to read `{path}`: {err}")))?;
    Ok((source, path.to_string()))
}

fn print_tokens(source: &str, tokens: &[orin_lang::Token]) {
    println!("{:<12} {:<14} {:<16} text", "line:col", "bytes", "kind");
    println!("{}", "-".repeat(64));
    for token in tokens {
        let location = format!("{}:{}", token.span.line, token.span.column);
        let bytes = format!("{}..{}", token.span.start, token.span.end);
        let text = source
            .get(token.span.start..token.span.end)
            .unwrap_or("")
            .replace('\n', "\\n")
            .replace('\t', "\\t");
        println!(
            "{location:<12} {bytes:<14} {kind:<16} {text}",
            kind = format!("{:?}", token.kind)
        );
    }
}

fn cli_interpreter(script_args: Vec<String>, allow_io: bool) -> Interpreter {
    let mut interpreter = Interpreter::new();
    interpreter.set_global(
        "args",
        Value::list(script_args.into_iter().map(Value::string).collect()),
    );
    if allow_io {
        interpreter.register_native("read_file", Arity::Exact(1), |_, args| {
            let path = args[0]
                .as_str()
                .ok_or_else(|| OrinError::new(ErrorKind::Type, "read_file needs a string path"))?;
            std::fs::read_to_string(path)
                .map(Value::string)
                .map_err(|error| {
                    OrinError::new(ErrorKind::Runtime, format!("cannot read `{path}`: {error}"))
                })
        });
        interpreter.register_native("write_file", Arity::Exact(2), |_, args| {
            let path = args[0]
                .as_str()
                .ok_or_else(|| OrinError::new(ErrorKind::Type, "write_file needs a string path"))?;
            let contents = args[1].display();
            std::fs::write(path, contents).map_err(|error| {
                OrinError::new(
                    ErrorKind::Runtime,
                    format!("cannot write `{path}`: {error}"),
                )
            })?;
            Ok(Value::Nil)
        });
    }
    interpreter
}

fn run_repl() -> Result<(), (u8, String)> {
    let terminal = std::io::stdin().is_terminal();
    let mut interpreter = cli_interpreter(Vec::new(), true);
    let mut buffer = String::new();
    let mut line = String::new();

    if terminal {
        println!(
            "Orin {} - type :help for commands, :quit to leave",
            orin_lang::VERSION
        );
    }

    loop {
        if terminal {
            print!(
                "{}",
                if buffer.is_empty() {
                    "orin> "
                } else {
                    "  ...> "
                }
            );
            let _ = std::io::stdout().flush();
        }

        line.clear();
        let read = std::io::stdin()
            .read_line(&mut line)
            .map_err(|err| (1, format!("failed to read input: {err}")))?;
        if read == 0 {
            if terminal {
                println!();
            }
            break;
        }

        if buffer.is_empty() {
            let command = line.trim();
            if command.is_empty() {
                continue;
            }
            if command == ":q" || command == ":quit" || command == ":exit" {
                break;
            }
            if command == ":help" {
                print_repl_help();
                continue;
            }
            if command == ":reset" {
                interpreter = cli_interpreter(Vec::new(), true);
                println!("reset");
                continue;
            }
            if command == ":vars" {
                for name in interpreter.global_names() {
                    if let Some(value) = interpreter.get_global(&name) {
                        println!("{name} = {}", value.display());
                    }
                }
                continue;
            }
            if let Some(path) = command.strip_prefix(":load ") {
                let path = path.trim();
                let (source, display_name) = read_source(path)?;
                match interpreter.eval(&source, &display_name) {
                    Ok(_) => {}
                    Err(err) => println!("{}", interpreter.render_error(&err)),
                }
                continue;
            }
            if command.starts_with(':') {
                println!("unknown command `{command}`; try :help");
                continue;
            }
        }

        buffer.push_str(&line);
        let blank_line = line.trim().is_empty();
        if buffer.trim().is_empty() {
            continue;
        }
        if !orin_lang::is_incomplete(&buffer) || blank_line {
            match interpreter.eval(&buffer, "<repl>") {
                Ok(value) => {
                    if !matches!(value, Value::Nil) {
                        println!("{}", value.display());
                    }
                }
                Err(err) => println!("{}", err.render(&buffer)),
            }
            buffer.clear();
        }
    }
    Ok(())
}

fn print_repl_help() {
    println!("commands:");
    println!("  :help     show this help");
    println!("  :vars     list global names and values");
    println!("  :load F   load and run a file");
    println!("  :reset    forget all globals");
    println!("  :quit     leave the REPL");
    println!();
    println!("Blank line after an incomplete block forces an error report.");
}

fn help_text() -> &'static str {
    "usage: orin <run|repl|tokens|ast|check|disasm> [file]\n       orin --version"
}

fn print_help() {
    println!("{}", orin_lang::about());
    println!();
    println!("{}", help_text());
    println!();
    println!("commands:");
    println!("  tokens <file>   print the token stream");
    println!("  run [--vm] [--max-steps N] [--no-io] <file> [args...]   run a program");
    println!("  repl            interactive prompt");
    println!("  ast <file>      print the syntax tree (--debug for spans)");
    println!("  check <file>    parse only");
    println!("  disasm <file>   print bytecode (checkpoint 8)");
}

// Keep the import used once error rendering moves into a shared helper.
#[allow(dead_code)]
fn _assert_error_type(_: &OrinError) {}
