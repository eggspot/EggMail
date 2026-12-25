use super::{COLOR_VALUES, color_near, color_value};
use crate::personal_collections::COLORS;

#[test]
fn every_color_leads_back_to_itself() {
    assert_eq!(COLOR_VALUES.map(|(name, _)| name), COLORS);
    for name in COLORS {
        assert_eq!(color_near(&color_value(name)), name);
    }
}

#[test]
fn colors_of_other_programs_become_the_nearest_one() {
    assert_eq!(color_near("#FF2968FF"), "red");
    assert_eq!(color_near("#1BADF8"), "blue");
    assert_eq!(color_near("no color"), "blue");
}
