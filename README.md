# Orin

A small C-style scripting language implemented in Rust. 
The language is highly experimental and its changing rapidly because of active development
Documentation will be ready when the language reaches to a stable point

## Layout

```text
crates/orin-lang/          the language library
  src/                     lexer, parser, AST, values, interpreter, stdlib, VM
  examples/embed.rs        a Rust host example
crates/orin/               the command-line host
examples/scripts/          Orin programs
```

## Build and test

```sh
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
```

## Run

```sh
cargo run -p orin -- run examples/scripts/basics.orin
cargo run -p orin -- run --vm examples/scripts/functions.orin
cargo run -p orin -- disasm examples/scripts/basics.orin
cargo run -p orin -- repl
cargo run -p orin-lang --example embed
```

The CLI host adds `read_file`, `write_file`, and the `args` global. Use
`--no-io` to remove the file functions:

```sh
cargo run -p orin -- run --no-io --max-steps 100000 script.orin arg1 arg2
```

## Language in one minute

```orin
var name = "Orin";
var items = [1, 2, 3];

fn add(a, b) {
    return a + b;
}

for item in items {
    print name, item, add(item, 10);
}
```

`var` declares, `=>` assigns, `print` writes output, blocks use braces, and
simple statements use semicolons.

## License

AGPL-3.0-only. See `LICENSE`.
