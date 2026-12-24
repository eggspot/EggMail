use super::CompanyPolicy;

#[test]
fn a_policy_that_names_a_part_keeps_the_defaults_of_the_rest() {
    let policy: CompanyPolicy = serde_json::from_str(r#"{"requiresSecondFactor":true}"#).expect("readable");
    assert_eq!(policy, CompanyPolicy { requires_second_factor: true, ..CompanyPolicy::default() });
    assert_eq!(serde_json::from_str::<CompanyPolicy>(&policy.to_json()).expect("readable"), policy);
}

#[test]
fn a_dangerous_file_is_known_by_its_last_extension() {
    let policy = CompanyPolicy::default();
    for name in ["setup.exe", "invoice.pdf.JS", "photo.scr. ", "a.vbs"] {
        assert!(policy.is_dangerous(name), "{name}");
    }

    for name in ["invoice.pdf", "exe", "notes.exe.txt", ""] {
        assert!(!policy.is_dangerous(name), "{name}");
    }
}

#[test]
fn a_company_can_ask_for_longer_passwords() {
    let policy = CompanyPolicy { shortest_password: 14, ..CompanyPolicy::default() };
    assert!(policy.password_problem("thirteenchars").is_some_and(|problem| problem.contains("14")));
    assert_eq!(policy.password_problem("fourteen chars"), None);
}
