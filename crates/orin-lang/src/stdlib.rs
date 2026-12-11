//! Built-in native functions.
//!
//! These are ordinary Rust functions registered in the global environment.
//! They show the same embedding interface a host application uses; there is
//! no privileged "builtin" mechanism.

use crate::error::{ErrorKind, OrinError, OrinResult};
use crate::interpreter::Interpreter;
use crate::value::{Arity, Value};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn install(interpreter: &mut Interpreter) {
    interpreter.register_native("len", Arity::Exact(1), len);
    interpreter.register_native("type", Arity::Exact(1), type_of);
    interpreter.register_native("str", Arity::Exact(1), to_string);
    interpreter.register_native("num", Arity::Exact(1), to_number);
    interpreter.register_native("bool", Arity::Exact(1), to_bool);
    interpreter.register_native("push", Arity::Exact(2), push);
    interpreter.register_native("pop", Arity::Exact(1), pop);
    interpreter.register_native("keys", Arity::Exact(1), keys);
    interpreter.register_native("values", Arity::Exact(1), values);
    interpreter.register_native("has", Arity::Exact(2), has);
    interpreter.register_native("contains", Arity::Exact(2), contains);
    interpreter.register_native("join", Arity::Exact(2), join);
    interpreter.register_native("split", Arity::Exact(2), split);
    interpreter.register_native("upper", Arity::Exact(1), upper);
    interpreter.register_native("lower", Arity::Exact(1), lower);
    interpreter.register_native("trim", Arity::Exact(1), trim);
    interpreter.register_native("replace", Arity::Exact(3), replace);
    interpreter.register_native("starts_with", Arity::Exact(2), starts_with);
    interpreter.register_native("ends_with", Arity::Exact(2), ends_with);
    interpreter.register_native("find", Arity::Exact(2), find);
    interpreter.register_native("repeat", Arity::Exact(2), repeat);
    interpreter.register_native("chars", Arity::Exact(1), chars);
    interpreter.register_native("lines", Arity::Exact(1), lines);
    interpreter.register_native("format", Arity::AtLeast(1), format_value);
    interpreter.register_native("slice", Arity::AtLeast(2), slice);
    interpreter.register_native("range", Arity::AtLeast(1), range);
    interpreter.register_native("assert", Arity::AtLeast(1), assert_value);
    interpreter.register_native("remove", Arity::Exact(2), remove);
    interpreter.register_native("abs", Arity::Exact(1), abs);
    interpreter.register_native("floor", Arity::Exact(1), floor);
    interpreter.register_native("ceil", Arity::Exact(1), ceil);
    interpreter.register_native("sqrt", Arity::Exact(1), sqrt);
    interpreter.register_native("pow", Arity::Exact(2), pow);
    interpreter.register_native("min", Arity::AtLeast(1), min);
    interpreter.register_native("max", Arity::AtLeast(1), max);
    interpreter.register_native("clock", Arity::Exact(0), clock);
}

fn err(message: impl Into<String>) -> OrinError {
    OrinError::new(ErrorKind::Runtime, message)
}

fn type_err(message: impl Into<String>) -> OrinError {
    OrinError::new(ErrorKind::Type, message)
}

fn expect_number(value: &Value, what: &str) -> OrinResult<f64> {
    value.as_number().ok_or_else(|| {
        type_err(format!(
            "{what} must be a number, got a {}",
            value.type_name()
        ))
    })
}

fn expect_integer(value: &Value, what: &str) -> OrinResult<i64> {
    let number = expect_number(value, what)?;
    if !number.is_finite() || number.fract() != 0.0 {
        return Err(type_err(format!(
            "{what} must be a whole number, got {number}"
        )));
    }
    Ok(number as i64)
}

fn expect_string<'a>(value: &'a Value, what: &str) -> OrinResult<&'a str> {
    value.as_str().ok_or_else(|| {
        type_err(format!(
            "{what} must be a string, got a {}",
            value.type_name()
        ))
    })
}

fn len(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let count = match &args[0] {
        Value::Str(text) => text.chars().count(),
        Value::List(items) => items.borrow().len(),
        Value::Map(map) => map.borrow().len(),
        other => {
            return Err(type_err(format!(
                "len works on strings, lists, and maps; got a {}",
                other.type_name()
            )))
        }
    };
    Ok(Value::Number(count as f64))
}

fn type_of(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    Ok(Value::string(args[0].type_name()))
}

fn to_string(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    Ok(Value::string(match &args[0] {
        Value::Str(text) => text.to_string(),
        other => other.repr(),
    }))
}

fn to_number(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    match &args[0] {
        Value::Number(number) => Ok(Value::Number(*number)),
        Value::Bool(value) => Ok(Value::Number(if *value { 1.0 } else { 0.0 })),
        Value::Str(text) => text
            .trim()
            .parse::<f64>()
            .map(Value::Number)
            .map_err(|_| err(format!("cannot convert {text:?} to a number"))),
        other => Err(type_err(format!(
            "cannot convert a {} to a number",
            other.type_name()
        ))),
    }
}

fn to_bool(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    Ok(Value::Bool(args[0].is_truthy()))
}

fn push(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let Some(items) = args[0].as_list() else {
        return Err(type_err(format!(
            "push needs a list, got a {}",
            args[0].type_name()
        )));
    };
    items.borrow_mut().push(args[1].clone());
    Ok(Value::Nil)
}

fn pop(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let Some(items) = args[0].as_list() else {
        return Err(type_err(format!(
            "pop needs a list, got a {}",
            args[0].type_name()
        )));
    };
    let popped = items.borrow_mut().pop();
    popped.ok_or_else(|| err("pop from an empty list"))
}

fn keys(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let Some(map) = args[0].as_map() else {
        return Err(type_err(format!(
            "keys needs a map, got a {}",
            args[0].type_name()
        )));
    };
    let keys = map.borrow().keys();
    Ok(Value::list(keys.into_iter().map(Value::string).collect()))
}

fn values(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let Some(map) = args[0].as_map() else {
        return Err(type_err(format!(
            "values needs a map, got a {}",
            args[0].type_name()
        )));
    };
    let values = map.borrow().values();
    Ok(Value::list(values))
}

fn has(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let Some(map) = args[0].as_map() else {
        return Err(type_err(format!(
            "has needs a map, got a {}",
            args[0].type_name()
        )));
    };
    let key = expect_string(&args[1], "a map key")?;
    let present = map.borrow().contains_key(key);
    Ok(Value::Bool(present))
}

fn contains(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    match &args[0] {
        Value::Str(text) => {
            let needle = expect_string(&args[1], "the substring")?;
            Ok(Value::Bool(text.contains(needle)))
        }
        Value::List(items) => Ok(Value::Bool(
            items.borrow().iter().any(|item| item == &args[1]),
        )),
        Value::Map(map) => {
            let key = expect_string(&args[1], "a map key")?;
            let present = map.borrow().contains_key(key);
            Ok(Value::Bool(present))
        }
        other => Err(type_err(format!(
            "contains works on strings, lists, and maps; got a {}",
            other.type_name()
        ))),
    }
}

fn join(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let Some(items) = args[0].as_list() else {
        return Err(type_err(format!(
            "join needs a list, got a {}",
            args[0].type_name()
        )));
    };
    let separator = expect_string(&args[1], "the separator")?;
    let text = items
        .borrow()
        .iter()
        .map(Value::display)
        .collect::<Vec<_>>()
        .join(separator);
    Ok(Value::string(text))
}

fn split(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let text = expect_string(&args[0], "the text")?;
    let separator = expect_string(&args[1], "the separator")?;
    if separator.is_empty() {
        return Err(err("split separator cannot be empty"));
    }
    Ok(Value::list(
        text.split(separator).map(Value::string).collect::<Vec<_>>(),
    ))
}

fn upper(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let text = expect_string(&args[0], "upper argument")?;
    Ok(Value::string(text.to_uppercase()))
}

fn lower(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let text = expect_string(&args[0], "lower argument")?;
    Ok(Value::string(text.to_lowercase()))
}

fn trim(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let text = expect_string(&args[0], "trim argument")?;
    Ok(Value::string(text.trim()))
}

fn replace(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let text = expect_string(&args[0], "the text")?;
    let from = expect_string(&args[1], "the text to replace")?;
    let to = expect_string(&args[2], "the replacement")?;
    if from.is_empty() {
        return Err(err("replace cannot search for an empty string"));
    }
    Ok(Value::string(text.replace(from, to)))
}

fn starts_with(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let text = expect_string(&args[0], "the text")?;
    let prefix = expect_string(&args[1], "the prefix")?;
    Ok(Value::Bool(text.starts_with(prefix)))
}

fn ends_with(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let text = expect_string(&args[0], "the text")?;
    let suffix = expect_string(&args[1], "the suffix")?;
    Ok(Value::Bool(text.ends_with(suffix)))
}

fn find(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let text = expect_string(&args[0], "the text")?;
    let needle = expect_string(&args[1], "the text to find")?;
    match text.find(needle) {
        Some(byte_index) => Ok(Value::Number(text[..byte_index].chars().count() as f64)),
        None => Ok(Value::Number(-1.0)),
    }
}

fn repeat(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let text = expect_string(&args[0], "the text")?;
    let count = expect_integer(&args[1], "the repeat count")?;
    if count < 0 {
        return Err(err("repeat count cannot be negative"));
    }
    let size = text
        .len()
        .checked_mul(count as usize)
        .ok_or_else(|| err("repeat result is too large"))?;
    if size > 1_000_000 {
        return Err(err("repeat result would be larger than 1,000,000 bytes"));
    }
    Ok(Value::string(text.repeat(count as usize)))
}

fn chars(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let text = expect_string(&args[0], "the text")?;
    Ok(Value::list(
        text.chars()
            .map(|ch| Value::string(ch.to_string()))
            .collect(),
    ))
}

fn lines(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let text = expect_string(&args[0], "the text")?;
    let mut parts: Vec<&str> = text.lines().collect();
    if text.ends_with('\n') && parts.is_empty() {
        parts.push("");
    }
    Ok(Value::list(parts.into_iter().map(Value::string).collect()))
}

fn format_value(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let template = expect_string(&args[0], "the format template")?;
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    let mut next_arg = 1;
    while let Some(ch) = chars.next() {
        if ch == '{' {
            match chars.peek() {
                Some('{') => {
                    chars.next();
                    out.push('{');
                }
                Some('}') => {
                    chars.next();
                    let value = args
                        .get(next_arg)
                        .ok_or_else(|| err("format has more `{}` placeholders than arguments"))?;
                    out.push_str(&value.display());
                    next_arg += 1;
                }
                _ => out.push('{'),
            }
        } else if ch == '}' {
            if chars.peek() == Some(&'}') {
                chars.next();
            }
            out.push('}');
        } else {
            out.push(ch);
        }
    }
    if next_arg < args.len() {
        return Err(err(format!(
            "format has {} unused argument(s)",
            args.len() - next_arg
        )));
    }
    Ok(Value::string(out))
}

fn slice(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    if args.len() > 3 {
        return Err(err("slice takes a value, a start, and an optional end"));
    }
    match &args[0] {
        Value::List(items) => {
            let items = items.borrow();
            let (start, end) = slice_bounds(&items.len(), &args[1..])?;
            Ok(Value::list(items[start..end].to_vec()))
        }
        Value::Str(text) => {
            let chars: Vec<char> = text.chars().collect();
            let (start, end) = slice_bounds(&chars.len(), &args[1..])?;
            Ok(Value::string(chars[start..end].iter().collect::<String>()))
        }
        other => Err(type_err(format!(
            "slice works on lists and strings; got a {}",
            other.type_name()
        ))),
    }
}

fn slice_bounds(len: &usize, args: &[Value]) -> OrinResult<(usize, usize)> {
    let mut start = expect_integer(&args[0], "the slice start")?;
    if start < 0 {
        start += *len as i64;
    }
    let mut end = match args.get(1) {
        Some(value) => {
            let mut end = expect_integer(value, "the slice end")?;
            if end < 0 {
                end += *len as i64;
            }
            end
        }
        None => *len as i64,
    };
    start = start.clamp(0, *len as i64);
    end = end.clamp(0, *len as i64);
    if end < start {
        end = start;
    }
    Ok((start as usize, end as usize))
}

fn range(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let (start, end, step) = match args.len() {
        1 => (0, expect_integer(&args[0], "range end")?, 1),
        2 => (
            expect_integer(&args[0], "range start")?,
            expect_integer(&args[1], "range end")?,
            1,
        ),
        3 => (
            expect_integer(&args[0], "range start")?,
            expect_integer(&args[1], "range end")?,
            expect_integer(&args[2], "range step")?,
        ),
        _ => return Err(err("range takes 1, 2, or 3 numbers")),
    };
    if step == 0 {
        return Err(err("range step cannot be zero"));
    }
    let count = if step > 0 {
        ((end - start).max(0) + step - 1) / step
    } else {
        ((start - end).max(0) + (-step) - 1) / (-step)
    };
    if count > 1_000_000 {
        return Err(err("range would create more than 1,000,000 items"));
    }
    let mut values = Vec::with_capacity(count as usize);
    let mut current = start;
    if step > 0 {
        while current < end {
            values.push(Value::Number(current as f64));
            current += step;
        }
    } else {
        while current > end {
            values.push(Value::Number(current as f64));
            current += step;
        }
    }
    Ok(Value::list(values))
}

fn assert_value(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    if args[0].is_truthy() {
        return Ok(Value::Nil);
    }
    let message = match args.get(1) {
        Some(value) => value.display(),
        None => "assertion failed".to_string(),
    };
    Err(err(message))
}

fn remove(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let Some(map) = args[0].as_map() else {
        return Err(type_err(format!(
            "remove needs a map, got a {}",
            args[0].type_name()
        )));
    };
    let key = expect_string(&args[1], "a map key")?;
    let removed = map.borrow_mut().remove(key);
    Ok(removed.unwrap_or(Value::Nil))
}

fn abs(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    Ok(Value::Number(
        expect_number(&args[0], "abs argument")?.abs(),
    ))
}

fn floor(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    Ok(Value::Number(
        expect_number(&args[0], "floor argument")?.floor(),
    ))
}

fn ceil(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    Ok(Value::Number(
        expect_number(&args[0], "ceil argument")?.ceil(),
    ))
}

fn sqrt(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let value = expect_number(&args[0], "sqrt argument")?;
    if value < 0.0 {
        return Err(err("sqrt of a negative number"));
    }
    Ok(Value::Number(value.sqrt()))
}

fn pow(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    let base = expect_number(&args[0], "pow base")?;
    let exponent = expect_number(&args[1], "pow exponent")?;
    Ok(Value::Number(base.powf(exponent)))
}

fn min(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    pick_extreme(args, true)
}

fn max(_: &mut Interpreter, args: &[Value]) -> OrinResult<Value> {
    pick_extreme(args, false)
}

fn pick_extreme(args: &[Value], want_min: bool) -> OrinResult<Value> {
    if args.iter().all(|value| value.as_number().is_some()) {
        let mut numbers = args.iter().map(|value| value.as_number().unwrap());
        let mut best = numbers.next().unwrap();
        for number in numbers {
            if (want_min && number < best) || (!want_min && number > best) {
                best = number;
            }
        }
        return Ok(Value::Number(best));
    }
    if args.iter().all(|value| value.as_str().is_some()) {
        let mut strings = args.iter().map(|value| value.as_str().unwrap());
        let mut best = strings.next().unwrap();
        for text in strings {
            if (want_min && text < best) || (!want_min && text > best) {
                best = text;
            }
        }
        return Ok(Value::string(best));
    }
    Err(type_err("min and max need all numbers or all strings"))
}

fn clock(_: &mut Interpreter, _: &[Value]) -> OrinResult<Value> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0);
    Ok(Value::Number(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interpreter::Output;

    fn run(source: &str) -> Result<String, crate::error::OrinError> {
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        interpreter.eval(source, "test.orin")?;
        Ok(interpreter.take_output())
    }

    #[test]
    fn length_type_and_conversion() {
        assert_eq!(
            run(r#"print len("héllo"); print len([1, 2]); print type(1); print num("2.5") + 1;"#)
                .unwrap(),
            "5\n2\nnumber\n3.5\n"
        );
    }

    #[test]
    fn push_pop_keys_values() {
        let source = r#"
            var items = [1];
            push(items, 2);
            push(items, 3);
            print items;
            print pop(items);
            var m = {a: 1, b: 2};
            print keys(m);
            print values(m);
            print has(m, "a");
            print remove(m, "a");
            print m;
        "#;
        assert_eq!(
            run(source).unwrap(),
            "[1, 2, 3]\n3\n[\"a\", \"b\"]\n[1, 2]\ntrue\n1\n{\"b\": 2}\n"
        );
    }

    #[test]
    fn join_split_slice_and_contains() {
        let source = r#"
            print join(["a", "b", "c"], "-");
            print split("a,b,c", ",");
            print slice([10, 20, 30, 40], 1, 3);
            print slice("hello", 1, -1);
            print contains("hello", "ell");
            print contains([1, 2, 3], 2);
        "#;
        assert_eq!(
            run(source).unwrap(),
            "a-b-c\n[\"a\", \"b\", \"c\"]\n[20, 30]\nell\ntrue\ntrue\n"
        );
    }

    #[test]
    fn string_toolkit() {
        let source = r#"
            print upper("Orin");
            print lower("ORIN");
            print trim("  hi  ");
            print replace("a-b-c", "-", "+");
            print starts_with("hello", "he");
            print ends_with("hello", "lo");
            print find("hello", "ll");
            print find("hello", "zz");
            print repeat("ab", 3);
            print chars("abc");
            print lines("a\nb\nc");
            print format("hello {}, you are {}!", "Ada", 36);
            print format("{{literal}} {}", 1);
        "#;
        assert_eq!(
            run(source).unwrap(),
            "ORIN\norin\nhi\na+b+c\ntrue\ntrue\n2\n-1\nababab\n[\"a\", \"b\", \"c\"]\n[\"a\", \"b\", \"c\"]\nhello Ada, you are 36!\n{literal} 1\n"
        );
    }

    #[test]
    fn range_and_math() {
        assert_eq!(
            run("print range(4); print range(2, 5); print range(5, 0, -2); print sqrt(9); print min(3, 1, 2);")
                .unwrap(),
            "[0, 1, 2, 3]\n[2, 3, 4]\n[5, 3, 1]\n3\n1\n"
        );
    }

    #[test]
    fn assert_reports_its_message() {
        let err = run("assert(1 == 2, \"math is broken\");").unwrap_err();
        assert!(err.message.contains("math is broken"));
    }

    #[test]
    fn type_errors_are_clear() {
        let err = run("len(1);").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Type);
        assert!(err.message.contains("len works on"));
    }

    #[test]
    fn format_argument_count_is_checked() {
        let err = run("format(\"{} {}\", 1);").unwrap_err();
        assert!(err.message.contains("more `{}` placeholders"));
        let err = run("format(\"{}\", 1, 2);").unwrap_err();
        assert!(err.message.contains("unused argument"));
    }
}
