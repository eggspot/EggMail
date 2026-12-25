use bytes::Bytes;
use eggmail_core::EmailAddress;
use uuid::Uuid;

use super::{UnsubscribeLinks, with_links};

const TENANT: Uuid = Uuid::from_u128(7);

fn links() -> UnsubscribeLinks {
    UnsubscribeLinks::new(&[1; 32], Some("https://mail.example.com".to_owned()))
}

fn address(text: &str) -> EmailAddress {
    EmailAddress::parse(text, true).unwrap()
}

#[test]
fn a_link_names_the_person_and_cannot_be_changed_to_another() {
    let link = links().link_for(TENANT, &address("lan@example.net")).unwrap();
    let token = link.strip_prefix("https://mail.example.com/unsubscribe/").unwrap();

    assert_eq!(links().read(token), Some((TENANT, "lan@example.net".to_owned())));
    let other = links().link_for(TENANT, &address("minh@example.net")).unwrap();
    let (_, tag) = token.split_once('.').unwrap();
    let forged = format!("{}.{tag}", other.rsplit('/').next().unwrap().split_once('.').unwrap().0);
    assert_eq!(links().read(&forged), None);
    assert_eq!(UnsubscribeLinks::new(&[2; 32], None).read(token), None);
}

#[test]
fn the_headers_replace_what_the_message_carried() {
    let message = Bytes::from_static(b"Subject: News\r\nList-Unsubscribe: <mailto:old@example.com>\r\n\r\nHello\r\n");

    let edited = with_links(&links(), TENANT, &[address("lan@example.net")], &message).unwrap();

    let text = String::from_utf8(edited.to_vec()).unwrap().replace("\r\n ", " ").replace("\r\n\t", " ");
    assert!(text.contains("List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n"), "{text}");
    assert_eq!(text.matches("List-Unsubscribe: ").count(), 1, "{text}");
    assert!(!text.contains("old@example.com"), "{text}");
}

#[test]
fn a_message_to_several_people_cannot_carry_the_link() {
    let message = Bytes::from_static(b"Subject: News\r\n\r\nHello\r\n");
    let recipients = [address("lan@example.net"), address("minh@example.net")];

    assert!(with_links(&links(), TENANT, &recipients, &message).is_err());
    let unnamed = UnsubscribeLinks::new(&[1; 32], None);
    assert!(with_links(&unnamed, TENANT, &recipients[..1], &message).is_err());
}
