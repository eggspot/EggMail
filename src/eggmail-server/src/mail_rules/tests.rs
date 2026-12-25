use super::{CompanyAction, MessageFacts, PersonalAction, PersonalRule, Rule, actions_for};
use crate::mailboxes::mail_content::MailContent;

const RAW: &str = "From: Big Shop <News@shop.example>\r\nTo: An <an@acme.test>\r\nCc: team@acme.test\r\n\
    Subject: =?utf-8?B?SMOzYSDEkcahbg==?= 4711\r\nList-Id: <news.shop.example>\r\nX-Mailer: Blast 3\r\n\
    MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\n\
    Your invoice is ready.\r\n--b\r\nContent-Type: application/pdf\r\n\
    Content-Disposition: attachment; filename=\"Invoice-7.PDF\"\r\n\r\nx\r\n--b--\r\n";

fn rule(conditions: &str, matches: &str) -> PersonalRule {
    let json = format!(r#"{{"matches":"{matches}","conditions":[{conditions}],"actions":[{{"do":"flag"}}]}}"#);
    serde_json::from_str(&json).unwrap_or_else(|error| panic!("{json}: {error}"))
}

fn content() -> MailContent {
    MailContent::read(RAW.into())
}

#[test]
fn every_part_of_a_message_can_be_looked_at() {
    let content = content();
    let facts = MessageFacts::new(&content, Some("bounce@mailer.example"), true);
    for (condition, expected) in [
        (r#"{"look":"from","test":"contains","value":"shop.EXAMPLE"}"#, true),
        (r#"{"look":"from","test":"is","value":"news@shop.example"}"#, true),
        (r#"{"look":"from","test":"ends_with","value":"@mailer.example"}"#, true),
        (r#"{"look":"from","test":"contains_not","value":"shop"}"#, false),
        (r#"{"look":"recipient","test":"is","value":"team@acme.test"}"#, true),
        (r#"{"look":"recipient","test":"is","value":"acme.test"}"#, false),
        (r#"{"look":"subject","test":"begins_with","value":"hóa đơn"}"#, true),
        (r#"{"look":"body","test":"contains","value":"INVOICE is"}"#, true),
        (r#"{"look":"header","name":"x-mailer","test":"contains","value":"blast"}"#, true),
        (r#"{"look":"header","name":"X-None","test":"contains","value":"a"}"#, false),
        (r#"{"look":"attachment_name","test":"ends_with","value":".pdf"}"#, true),
        (r#"{"look":"has_attachment","value":true}"#, true),
        (r#"{"look":"is_external","value":false}"#, false),
        (r#"{"look":"is_from_list","value":true}"#, true),
        (r#"{"look":"larger_than","bytes":100}"#, true),
        (r#"{"look":"larger_than","bytes":1000000}"#, false),
    ] {
        assert_eq!(rule(condition, "all").applies_to(&facts), expected, "{condition}");
    }
}

#[test]
fn a_rule_asks_for_all_or_for_any_of_its_conditions() {
    let content = content();
    let facts = MessageFacts::new(&content, None, false);
    let conditions = r#"{"look":"has_attachment","value":true},{"look":"is_external","value":true}"#;
    assert!(!rule(conditions, "all").applies_to(&facts));
    assert!(rule(conditions, "any").applies_to(&facts));
}

#[test]
fn rules_run_in_order_until_one_stops_them() {
    let content = content();
    let facts = MessageFacts::new(&content, None, false);
    let always = || Vec::from([super::Condition::HasAttachment { value: true }]);
    let rules = [
        Rule { matches: super::Match::All, conditions: always(), actions: vec![PersonalAction::Flag], stops: false },
        Rule { matches: super::Match::All, conditions: always(), actions: vec![PersonalAction::MarkRead], stops: true },
        Rule { matches: super::Match::All, conditions: always(), actions: vec![PersonalAction::Delete], stops: false },
    ];
    assert_eq!(actions_for(&rules, &facts), [&PersonalAction::Flag, &PersonalAction::MarkRead]);
}

#[test]
fn a_rule_that_cannot_work_is_explained() {
    let empty: PersonalRule = Rule { matches: super::Match::All, conditions: vec![], actions: vec![], stops: false };
    assert!(empty.problem(true, PersonalAction::problem).is_some());
    let forward = |address: &str| PersonalAction::Forward { addresses: vec![address.to_owned()] };
    assert!(forward("nobody").problem().is_some_and(|problem| problem.contains("nobody")));
    assert_eq!(forward("bob@example.org").problem(), None);
    assert!(CompanyAction::Refuse { text: "Không".to_owned() }.problem().is_some());
    assert_eq!(CompanyAction::Refuse { text: "Not today".to_owned() }.problem(), None);
}
