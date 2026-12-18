use bugfield::game::bag::{in_use, page};
use bugfield::proto::pb;

#[test]
fn pages_clamp_to_the_list() {
    assert_eq!(page(5, 1, 3), (1, 3));
    assert_eq!(page(5, 0, 0), (0, 5));
    assert_eq!(page(5, 4, 99), (4, 5));
    assert_eq!(page(2, 7, 9), (2, 2));
}

#[test]
fn in_use_preset_by_index_then_position() {
    let p = |i| pb::OutfitPreset {
        preset_index: i,
        ..Default::default()
    };
    let list = vec![p(5), p(0)];
    assert_eq!(
        in_use(&list, 0, |x| x.preset_index).unwrap().preset_index,
        0
    );
    assert_eq!(
        in_use(&list, 1, |x| x.preset_index).unwrap().preset_index,
        0,
        "no preset 1: position 1"
    );
    assert!(in_use(&list, 9, |x| x.preset_index).is_none());
}
