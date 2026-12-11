use std::collections::HashSet;

use octotask_core::Allowed;

#[test]
fn listed_ports_are_tried_in_order() {
    let allowed = Allowed::parse("9005, 9100-9102").unwrap();
    assert_eq!(allowed.candidates(None), [9005, 9100, 9101, 9102]);
}

#[test]
fn the_previous_port_comes_first_when_it_is_allowed() {
    let allowed = Allowed::parse("9005,9100-9102").unwrap();
    assert_eq!(allowed.candidates(Some(9101)), [9101, 9005, 9100, 9102]);
    assert_eq!(allowed.candidates(Some(80)), [9005, 9100, 9101, 9102]);
}

#[test]
fn any_tries_every_port_of_the_random_range_once() {
    let allowed = Allowed::parse("any").unwrap();
    let candidates = allowed.candidates(Some(20000));
    assert_eq!(candidates[0], 20000);
    assert_eq!(candidates.len(), 32767 - 10000 + 1);
    assert!(candidates.iter().all(|port| (10000..=32767).contains(port)));
    assert_eq!(
        candidates.iter().collect::<HashSet<_>>().len(),
        candidates.len()
    );
    assert_eq!(
        allowed.candidates(Some(80))[1..].len(),
        candidates.len() - 1
    );
}

#[test]
fn invalid_lists_are_refused() {
    for text in [
        "",
        "0",
        "65536",
        "9010-9005",
        "abc",
        "9005,,9006",
        "9005-",
        "-9005",
    ] {
        assert!(Allowed::parse(text).is_err(), "{text:?}");
    }
    assert_eq!(
        Allowed::parse("9010-9005").unwrap_err(),
        "has a range that ends before it starts"
    );
}
