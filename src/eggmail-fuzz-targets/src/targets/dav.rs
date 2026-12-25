use eggmail_dav::{Element, PropertyChange, PropertyRequest, Report};

pub(crate) fn run(input: &[u8]) {
    let _ = PropertyRequest::parse(input);
    let _ = PropertyChange::parse(input);
    if let Err(error) = Report::parse(input) {
        assert!(!error.to_string().is_empty(), "a refused question needs a reason");
    }

    if let Ok(element) = Element::parse(input) {
        let written = element.to_document();
        match Element::parse(written.as_bytes()) {
            Ok(read) => assert_eq!(outline_of(&read), outline_of(&element), "{written} reads back differently"),
            Err(error) => panic!("{written} does not read back: {error}"),
        }
    }
}

fn outline_of(element: &Element) -> Vec<(usize, String)> {
    let mut outline = Vec::new();
    add_to(&mut outline, element, 0);
    outline
}

fn add_to(outline: &mut Vec<(usize, String)>, element: &Element, depth: usize) {
    outline.push((depth, element.name.local.clone()));
    element.children.iter().for_each(|child| add_to(outline, child, depth + 1));
}
