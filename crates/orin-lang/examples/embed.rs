//! cargo run -p orin-lang --example embed

use orin_lang::{Arity, ErrorKind, Interpreter, OrinError, Output, Value};

fn main() {
    let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));

    interpreter.register_native("double", Arity::Exact(1), |_, args| {
        let number = args[0]
            .as_number()
            .ok_or_else(|| OrinError::new(ErrorKind::Type, "double needs a number"))?;
        Ok(Value::Number(number * 2.0))
    });

    interpreter.set_global("host_name", Value::string("Rust"));

    interpreter.register_module(
        "math",
        Value::map(vec![
            ("pi".to_string(), Value::Number(std::f64::consts::PI)),
            (
                "square".to_string(),
                Value::Native(std::rc::Rc::new(orin_lang::NativeFunction::new(
                    "square",
                    Arity::Exact(1),
                    |_, args| {
                        let n = args[0].as_number().unwrap_or(0.0);
                        Ok(Value::Number(n * n))
                    },
                ))),
            ),
        ]),
    );

    let script = r#"
        var total = 0;
        for n in [1, 2, 3] {
            total => total + n;
        }
        print "total =", total;
        print "double(21) =", double(21);
        print "hello from", host_name;

        use "math" as m;
        print "pi =", m.pi;
        print "square(7) =", m.square(7);

        fn add(a, b) {
            return a + b;
        }
        add(2, 3);
    "#;

    let last = interpreter
        .eval(script, "embedded.orin")
        .expect("the embedded script should run");

    println!("--- captured Orin output ---");
    print!("{}", interpreter.take_output());
    println!("--- back in Rust ---");
    println!("last expression: {}", last.display());

    let sum = interpreter
        .call_global("add", vec![Value::Number(10.0), Value::Number(32.0)])
        .expect("add should exist");
    println!("add(10, 32) from Rust: {}", sum.display());
}
