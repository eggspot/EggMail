use std::collections::HashSet;

use eggmail_core::ids;
use eggmail_storage::records::{Mailbox, MailboxStatus};
use time::macros::datetime;

use super::apple_profile::profile_of;
use super::autoconfig::config_of;
use super::autodiscover::{address_in, settings_for};
use super::escaped;
use crate::domains::records::WebService;
use crate::settings::mail_clients::MailServers;

fn servers() -> MailServers {
    MailServers { host: "mail.example.net".to_owned(), imap_port: Some(993), submission_port: 465 }
}

fn mailbox_named(display_name: &str) -> Mailbox {
    Mailbox {
        id: ids::new_id(),
        tenant_id: ids::new_id(),
        domain_id: ids::new_id(),
        address: "anna@example.org".to_owned(),
        display_name: display_name.to_owned(),
        status: MailboxStatus::Active,
        quota_bytes: None,
        daily_send_limit: None,
        external_id: None,
        created_at: datetime!(2026-10-12 12:30 UTC),
        deleted_at: None,
    }
}

fn value_after<'p>(profile: &'p str, key: &str) -> &'p str {
    let after_key = profile.split_once(&format!("<key>{key}</key>")).expect("the key is in the profile").1;
    after_key.trim_start().split('\n').next().expect("a value")
}

#[test]
fn text_from_people_never_becomes_markup() {
    assert_eq!(escaped("<b>\"A & B\"</b> 'x'\u{7}"), "&lt;b&gt;&quot;A &amp; B&quot;&lt;/b&gt; &apos;x&apos;");
    let profile = profile_of(&mailbox_named("Anna </string><key>x</key>"), &servers(), 993, None);
    assert_eq!(
        value_after(&profile, "EmailAccountName"),
        "<string>Anna &lt;/string&gt;&lt;key&gt;x&lt;/key&gt;</string>"
    );
}

#[test]
fn a_profile_names_both_servers_and_stays_the_same_for_a_mailbox() {
    let mailbox = mailbox_named("");
    let profile = profile_of(&mailbox, &servers(), 993, None);
    assert_eq!(profile, profile_of(&mailbox, &servers(), 993, None));
    for (key, value) in [
        ("EmailAddress", "<string>anna@example.org</string>"),
        ("EmailAccountName", "<string>anna@example.org</string>"),
        ("IncomingMailServerHostName", "<string>mail.example.net</string>"),
        ("IncomingMailServerPortNumber", "<integer>993</integer>"),
        ("IncomingMailServerUseSSL", "<true/>"),
        ("IncomingMailServerUsername", "<string>anna@example.org</string>"),
        ("OutgoingMailServerHostName", "<string>mail.example.net</string>"),
        ("OutgoingMailServerPortNumber", "<integer>465</integer>"),
        ("OutgoingMailServerUseSSL", "<true/>"),
    ] {
        assert_eq!(value_after(&profile, key), value, "{key}");
    }

    let identifier = format!("net.example.mail.mailbox.{}", ids::compact(mailbox.id));
    assert!(profile.contains(&format!("<string>{identifier}</string>")), "{profile}");
    assert!(profile.contains(&format!("<string>{identifier}.account</string>")), "{profile}");

    let ids: Vec<_> = profile.split("<key>PayloadUUID</key>").skip(1).map(|rest| rest.trim_start()).collect();
    let [account, whole] = ids[..] else { panic!("two ids in {profile}") };
    assert_ne!(account.lines().next(), whole.lines().next());
}

#[test]
fn a_profile_sets_up_calendars_and_contacts_where_the_web_address_is_known() {
    let mailbox = mailbox_named("Anna");
    let web = WebService::of_origin("https://mail.example.org").expect("a web address");
    let profile = profile_of(&mailbox, &servers(), 993, Some(&web));
    for prefix in ["CalDAV", "CardDAV"] {
        assert_eq!(value_after(&profile, &format!("{prefix}HostName")), "<string>mail.example.org</string>");
        assert_eq!(value_after(&profile, &format!("{prefix}Port")), "<integer>443</integer>");
        assert_eq!(value_after(&profile, &format!("{prefix}UseSSL")), "<true/>");
        assert_eq!(value_after(&profile, &format!("{prefix}Username")), "<string>anna@example.org</string>");
    }
    let ids = profile.split("<key>PayloadUUID</key>").skip(1).filter_map(|rest| rest.trim_start().lines().next());
    assert_eq!(ids.collect::<HashSet<_>>().len(), 4);
}

#[test]
fn an_automatic_setup_needs_imap() {
    let config = config_of(&servers(), Some("example.org")).expect("a config");
    assert!(config.contains("<emailProvider id=\"example.org\">"), "{config}");
    assert_eq!(config.matches("<hostname>mail.example.net</hostname>").count(), 2);
    assert_eq!(config.matches("<username>%EMAILADDRESS%</username>").count(), 2);
    assert_eq!(config.matches("<socketType>SSL</socketType>").count(), 2);

    let without_domain = config_of(&servers(), None).expect("a config");
    assert!(without_domain.contains("<domain>mail.example.net</domain>"), "{without_domain}");
    assert_eq!(config_of(&MailServers { imap_port: None, ..servers() }, None), None);
}

#[test]
fn outlook_gets_both_servers_for_the_address_it_asks_about() {
    let question = br#"<?xml version="1.0" encoding="utf-8"?>
        <Autodiscover xmlns="http://schemas.microsoft.com/exchange/autodiscover/outlook/requestschema/2006">
          <Request><EMailAddress>anna@example.org</EMailAddress>
          <AcceptableResponseSchema>http://schemas.microsoft.com/x</AcceptableResponseSchema></Request>
        </Autodiscover>"#;

    let address = address_in(question).expect("the address is found");
    let answer = settings_for(&servers(), &address).expect("settings");

    assert_eq!(address, "anna@example.org");
    for part in ["<Type>IMAP</Type>", "<Port>993</Port>", "<Type>SMTP</Type>", "<Port>465</Port>"] {
        assert!(answer.contains(part), "{part}");
    }
    assert_eq!(answer.matches("<LoginName>anna@example.org</LoginName>").count(), 2);
}

#[test]
fn a_question_without_a_usable_address_gets_no_settings() {
    for question in [
        "",
        "<a/>",
        "<EMailAddress></EMailAddress>",
        "<EMailAddress>no address</EMailAddress>",
        "<!DOCTYPE a [<!ENTITY b 'anna@example.org'>]><EMailAddress>&b;</EMailAddress>",
    ] {
        assert_eq!(address_in(question.as_bytes()), None, "{question}");
    }
}
