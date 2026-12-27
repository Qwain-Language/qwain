//! Persistent worker for benchmark.py. Build it against the release library.
#![forbid(unsafe_code)]
use qwain_core::script::{Script, Value};
use std::hint::black_box;
use std::io::{self, BufRead, Write};
use std::time::Instant;

fn count_many(xs: &[i64], repeats: i64) -> i64 {
    let mut total = 0;
    for _ in 0..repeats {
        total += black_box(xs).len() as i64;
    }
    total
}

fn dot(xs: &[i64], ys: &[i64]) -> i64 {
    let mut total = 0;
    for (x, y) in xs.iter().zip(ys) {
        total += x * y;
    }
    total
}

fn sparse(weights: &[i64], indices: &[i64]) -> i64 {
    let mut total = 0;
    for &i in indices {
        total += weights[i as usize];
    }
    total
}

fn branch(xs: &[i64]) -> i64 {
    let mut total = 0;
    for &x in xs {
        if x > 0 {
            total += x;
        } else {
            total -= 1;
        }
    }
    total
}

fn positives(xs: &[i64]) -> i64 {
    let mut total = 0;
    for &x in xs {
        if x <= 0 {
            continue;
        }
        total += x;
    }
    total
}

fn append_text(part: &str, repeats: i64) -> String {
    let mut text = String::new();
    for _ in 0..repeats {
        text.push_str(part);
    }
    text
}

fn measure<T: PartialEq>(repeats: usize, mut run: impl FnMut() -> T, expected: T) -> u128 {
    assert!(run() == expected);
    let start = Instant::now();
    for _ in 0..repeats {
        black_box(run());
    }
    let elapsed = start.elapsed().as_nanos();
    assert!(run() == expected);
    elapsed
}

fn main() {
    // No arguments is the process-startup control.
    let Some(name) = std::env::args().nth(1) else {
        return;
    };
    let code = Script::parse(include_str!("cases.qw")).unwrap();
    let plan = code.typed(&name).unwrap();
    let xs: Vec<i64> = (0..60000).map(|i| (i * 37 % 251) - 125).collect();
    let ys: Vec<i64> = (0..60000).map(|i| (i * 17 % 107) - 53).collect();
    let indices: Vec<i64> = (0..30000).map(|i| i * 101 % 60000).collect();
    let parts: Vec<_> = (0..4096).map(|i| ["Яя", "", "ab", "🙂"][i % 4]).collect();
    let list = |v: &[i64]| Value::List(v.iter().copied().map(Value::Int).collect());
    let args = match name.as_str() {
        "empty" => vec![],
        "count_many" => vec![list(&xs[..256]), Value::Int(1024)],
        "dot" => vec![list(&xs), list(&ys)],
        "sparse" => vec![list(&xs), list(&indices)],
        "branch" | "positives" => vec![list(&xs)],
        "append_text" => vec![Value::Str("Яя".into()), Value::Int(30000)],
        "join_text" => vec![Value::List(
            parts.iter().map(|s| Value::Str((*s).into())).collect(),
        )],
        _ => panic!("unknown case"),
    };
    let expected = code.call(&name, args.clone()).unwrap();
    assert_eq!(plan.call(args.clone()).unwrap(), expected);
    match &expected {
        Value::Int(n) => println!("{n}"),
        Value::Str(s) => println!("{s}"),
        _ => panic!("unexpected return type"),
    }
    io::stdout().flush().unwrap();
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let (engine, count) = line.split_once(' ').unwrap();
        let n: usize = count.parse().unwrap();
        assert!((1..=16_777_216).contains(&n));
        let elapsed = match (engine, name.as_str(), &expected) {
            ("source_shared", _, _) => code
                .with_caller(&name, |call| {
                    Ok(measure(n, || call(args.clone()).unwrap(), expected.clone()))
                })
                .unwrap(),
            ("typed_shared", _, _) => plan
                .with_caller(|call| {
                    Ok(measure(n, || call(args.clone()).unwrap(), expected.clone()))
                })
                .unwrap(),
            ("source", _, _) => measure(
                n,
                || code.call(&name, args.clone()).unwrap(),
                expected.clone(),
            ),
            ("typed", _, _) => measure(n, || plan.call(args.clone()).unwrap(), expected.clone()),
            ("rust", "empty", Value::Int(v)) => measure(n, || black_box(0_i64), *v),
            ("rust", "count_many", Value::Int(v)) => {
                measure(n, || count_many(black_box(&xs[..256]), black_box(1024)), *v)
            }
            ("rust", "dot", Value::Int(v)) => {
                measure(n, || dot(black_box(&xs), black_box(&ys)), *v)
            }
            ("rust", "sparse", Value::Int(v)) => {
                measure(n, || sparse(black_box(&xs), black_box(&indices)), *v)
            }
            ("rust", "branch", Value::Int(v)) => measure(n, || branch(black_box(&xs)), *v),
            ("rust", "positives", Value::Int(v)) => measure(n, || positives(black_box(&xs)), *v),
            ("rust", "append_text", Value::Str(v)) => measure(
                n,
                || append_text(black_box("Яя"), black_box(30000)),
                v.clone(),
            ),
            ("rust", "join_text", Value::Str(v)) => {
                measure(n, || black_box(&parts).join("|"), v.clone())
            }
            _ => panic!("unknown request"),
        };
        println!("{elapsed}");
        io::stdout().flush().unwrap();
    }
}
