use qwain_core::script::{typed::Type, Script};
const REPAIRS: &str = include_str!("../../../examples/quasimodo/repairs.qw");

#[test]
fn the_map_covers_all_repair_families_and_every_node_is_sliceable() {
    let source = REPAIRS.replace('\n', "\r\n");
    let script = Script::parse(&source).unwrap();
    let map = script.expression_targets().unwrap();
    assert!(map.unsupported().is_empty());
    let mut previous = 0;
    for (i, t) in map.items().iter().enumerate() {
        assert_eq!(t.id, format!("e{}", i + 1));
        assert!(t.offset > previous);
        previous = t.offset;
        assert_eq!(
            &source[t.offset..t.offset + t.expression.len()],
            t.expression
        );
        assert_eq!(
            t.line,
            source[..t.offset].bytes().filter(|&b| b == b'\n').count() + 1
        );
        assert!(t.examples.iter().all(|n| *n < t.line));
        assert!(!t.examples.is_empty());
    }
    for (name, expr) in [
        ("at_place", "place - 1"),
        ("middle_of_three", "ordered[1]"),
        ("from_end", "size - offset"),
        ("invoice", "price * quantity - discount"),
        ("pages", "(items + size - 1) // size"),
        ("elapsed", "hours * 60 + end_minute - start_minute"),
        ("entry", "active and not blocked"),
        ("shipping", "member or total >= 50"),
        ("overtime", "weekend or (hour < 9 or hour >= 18)"),
        ("Wallet.spend!", "self.balance - cost"),
        ("Counter.add!", "self.events + 1"),
        ("Stock.reserve!", "self.held + amount"),
    ] {
        let t = map
            .items()
            .iter()
            .find(|t| t.function == name && t.expression == expr)
            .unwrap_or_else(|| panic!("{name}"));
        let replacement = match t.expected {
            Type::Bool => "false",
            Type::Int => "42",
            _ => panic!(),
        };
        let candidate = map.replace(&t.id, replacement).unwrap();
        let mut intended = source.clone();
        intended.replace_range(t.offset..t.offset + expr.len(), replacement);
        assert_eq!(candidate, intended);
    }
}

#[test]
fn the_scope_excludes_branch_locals_and_types_are_checked_before_returning_source() {
    let source = "fn square(n: int) -> int:
    examples:
        2 => 4
    let x = n
    if n > 1:
        let y = x
        return y * x
    return x";
    let p = Script::parse(source).unwrap();
    let map = p.expression_targets().unwrap();
    let ids = map.items();
    assert_eq!(ids.len(), 5);
    assert_eq!(ids[0].variables, ["n"]);
    assert_eq!(ids[1].expected, Type::Bool);
    assert_eq!(ids[3].variables, ["n", "x", "y"]);
    assert_eq!(ids[4].variables, ["n", "x"]);
    for (id, new) in [
        ("e1", "n"),
        ("e2", "42"),
        ("e4", "true"),
        ("e5", "y"),
        ("e3", "n\n    return x"),
        ("e3", "n # hide"),
        ("e1", "1 else return 0"),
        ("e0", "n"),
        ("", "0"),
    ] {
        assert!(map.replace(id, new).is_err(), "{id} {new}");
    }
    let p = Script::parse("fn f(n: int) -> int:\n\tlet unused = 0\n\treturn n").unwrap();
    assert_eq!(
        p.expression_targets()
            .unwrap()
            .replace("e1", "false")
            .unwrap_err(),
        "edit.type_changed"
    );
}

#[test]
fn physical_coordinates_preserve_crlf_unicode_comments_and_nested_indices() {
    let source="## Оценки\r\nfn pick(xs: List[int], i: int) -> int:\r\n\texamples:\r\n\t\t([0, 1], 0) => 0\r\n\treturn xs[ xs[i] ]  # xs[i]";
    let script = Script::parse(source).unwrap();
    let map = script.expression_targets().unwrap();
    assert_eq!(map.items()[1].expression, "xs[i]");
    assert_eq!(
        map.replace("e2", "i + 1").unwrap(),
        source.replacen("xs[i]", "i + 1", 1)
    );
    assert!(map.replace("e2", "i] + xs[i").is_err());
    let multi =
        Script::parse("fn f(x: int) -> int:\n\tlet y = (\n\t\tx + 1\n\t)\n\treturn y").unwrap();
    let sites = multi.expression_targets().unwrap();
    assert_eq!(sites.items().len(), 1);
    assert_eq!(sites.items()[0].variables, ["x", "y"]);
}

#[test]
fn alternative_fields_are_distinct_even_if_their_original_values_are_the_same() {
    let source="type Point:\n\tx: int\n\ty: int\nfn Point.move!(n: int) -> int:\n\treturn n\n\t\tx: n\n\t\t# update y too\n\t\ty: n";
    let script = Script::parse(source).unwrap();
    let map = script.expression_targets().unwrap();
    assert_eq!(map.items().len(), 3);
    assert_eq!(
        map.replace("e3", "n - 1").unwrap(),
        source.replace("y: n", "y: n - 1")
    );
}
