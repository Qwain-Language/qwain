use qwain_core::script::{Script, Value};
use Value::{Int, Record, Str, Variant};

const WAREHOUSE: &str = include_str!("../../../examples/warehouse.qw");

#[test]
fn both_executors_check_the_result_and_the_entire_stock_record() {
    let script = Script::parse(WAREHOUSE).unwrap();
    let rows = script.test_typed("Stock.reserve!").unwrap();
    assert_eq!(rows.len(), 4);
    for row in rows {
        assert!(row.passed(), "{row:?}");
        let before = row.receiver.unwrap();
        let after = row.actual_receiver.unwrap();
        match row.actual {
            Variant(tag, _) if tag == "Err" => assert_eq!(before, after),
            Variant(tag, _) if tag == "Ok" => assert_ne!(before, after),
            other => panic!("unexpected reservation {other:?}"),
        }
    }

    let rows = script.test_typed("reserve").unwrap();
    assert_eq!(rows.len(), 5);
    for row in rows {
        assert!(row.passed(), "{row:?}");
    }
}

fn refusal(reason: &str) -> Value {
    Variant("Err".into(), vec![Variant(reason.into(), vec![])])
}

#[test]
fn a_receipt_includes_the_edit_and_the_other_product() {
    let script = Script::parse(WAREHOUSE).unwrap();
    let plan = script.typed("reserve").unwrap();
    for (product, free, held) in [("чай", 10, 2), ("кофе", 4, 3)] {
        for amount in [i64::MIN, -1, 0, 1, free - 1, free, free + 1, i64::MAX] {
            let args = vec![Str(product.into()), Int(amount)];
            let expected = if amount <= 0 {
                refusal("InvalidAmount")
            } else if amount > free {
                refusal("InsufficientStock")
            } else {
                let receipt = Record(
                    "Receipt".into(),
                    vec![
                        ("held".into(), Int(held + amount)),
                        ("total".into(), Int(5 + amount)),
                    ],
                );
                Variant("Ok".into(), vec![receipt])
            };
            assert_eq!(script.call("reserve", args.clone()).unwrap(), expected);
            assert_eq!(plan.call(args).unwrap(), expected, "{product} {amount}");
        }
    }
}

#[test]
fn a_missing_key_uses_the_edit_fallback_before_checking_the_amount() {
    let script = Script::parse(WAREHOUSE).unwrap();
    for key in ["", "какао", "{product}"] {
        let args = vec![Str(key.into()), Int(0)];
        assert_eq!(
            script.call("reserve", args.clone()).unwrap(),
            refusal("UnknownItem")
        );
        assert_eq!(
            script.call_typed("reserve", args).unwrap(),
            refusal("UnknownItem")
        );
    }
}

#[test]
fn an_unbalanced_change_fails_the_method_contract_inside_edit() {
    let source = WAREHOUSE.replace("free: self.free - amount", "free: self.free");
    let script = Script::parse(&source).unwrap();
    let args = vec![Str("чай".into()), Int(1)];
    for result in [
        script.call("reserve", args.clone()),
        script.call_typed("reserve", args),
    ] {
        let error = result.unwrap_err();
        assert!(error.contains("contract.failed Stock.reserve!"), "{error}");
    }
}
