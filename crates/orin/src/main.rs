use orin_lang::Lexer;
use std::fs;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") | Some("-V") => {
            println!("{}", orin_lang::about());
            ExitCode::SUCCESS
        },
        Some("check") => {
            let Some(path) = args.get(1) else {
                eprintln!("usage: orin check <file>");
                return ExitCode::from(2);
            };
            let source = fs::read_to_string(path).unwrap_or_else(|err| {
                eprintln!("failed to read `{path}`: {err}");
                std::process::exit(1);
            });
            match orin_lang::parse(&source, path) {
                Ok(ast) => {
                    println!("ok: {} statement(s)", ast.len());
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("{}", err.render(&source));
                    ExitCode::from(1)
                }
            }
        },
        Some("ast") => {
            let Some(path) = args.get(1) else {
                eprintln!("usage: orin ast <file>");
                return ExitCode::from(2);
            };
            let source = fs::read_to_string(path).unwrap_or_else(|err| {
                eprintln!("failed to read `{path}`: {err}");
                std::process::exit(1);
            });
            match orin_lang::parse(&source, path) {
                Ok(ast) => {
                    print!("{}", orin_lang::ast::pretty_program(&ast));
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("{}", err.render(&source));
                    ExitCode::from(1)
                }
            }
        },

        Some("tokens") => {
            let Some(path) = args.get(1) else {
                eprintln!("usage: orin tokens <file>");
                return ExitCode::from(2);
            };
            let source = match fs::read_to_string(path) {
                Ok(source) => source,
                Err(err) => {
                    eprintln!("failed to read `{path}`: {err}");
                    return ExitCode::from(1);
                }
            };
            match Lexer::new(&source, path).tokenize() {
                Ok(tokens) => {
                    println!("{:<12} {:<14} {:<20} text", "line:col", "bytes", "kind");
                    for token in tokens {
                        let loc = format!("{}:{}", token.span.line, token.span.column);
                        let bytes = format!("{}..{}", token.span.start, token.span.end);
                        let text = source
                            .get(token.span.start..token.span.end)
                            .unwrap_or("")
                            .replace('\n', "\\n");
                        println!("{loc:<12} {bytes:<14} {:<20} {text}", format!("{:?}", token.kind));
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("{}", err.render(&source));
                    ExitCode::from(1)
                }
            }
        }
        other => {
            eprintln!("unknown command: {other:?}");
            ExitCode::from(2)
        }
    }
}