use eggmail_mime::HeaderList;

use super::Unsubscribe;

fn read(headers: &str) -> Option<Unsubscribe> {
    Unsubscribe::of(&HeaderList::parse(format!("{headers}\r\n\r\n").as_bytes()))
}

#[test]
fn one_click_needs_a_secure_page_and_the_header_that_allows_it() {
    let post = "List-Unsubscribe-Post: List-Unsubscribe=One-Click";
    let cases = [
        (format!("List-Unsubscribe: <https://shop.example/u/1>\r\n{post}"), true),
        (
            format!("List-Unsubscribe: <mailto:u@shop.example?subject=stop>,\r\n <https://shop.example/u/1>\r\n{post}"),
            true,
        ),
        ("List-Unsubscribe: <https://shop.example/u/1>".to_owned(), false),
        (format!("List-Unsubscribe: <http://shop.example/u/1>, <mailto:u@shop.example>\r\n{post}"), false),
    ];
    for (headers, is_one_click) in cases {
        assert_eq!(read(&headers).unwrap().is_one_click, is_one_click, "{headers}");
    }
}

#[test]
fn an_address_to_write_to_is_kept_with_its_subject() {
    let unsubscribe = read("List-Unsubscribe: <mailto:leave@list.example?subject=unsubscribe>").unwrap();

    assert_eq!(unsubscribe.address.as_deref(), Some("mailto:leave@list.example?subject=unsubscribe"));
    assert_eq!(unsubscribe.page, None);
}

#[test]
fn headers_that_name_no_usable_address_offer_nothing() {
    for headers in ["Subject: x", "List-Unsubscribe: shop.example", "List-Unsubscribe: <javascript:alert(1)>"] {
        assert_eq!(read(headers), None, "{headers}");
    }
}
