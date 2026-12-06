
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") | Some("-V") => println!("{}", orin_lang::about()),
        _ => {
            println!("{}", orin_lang::about());
            println!("usage: orin <run|repl|tokens|ast|check|disasm> [file]");
        }
    }
}