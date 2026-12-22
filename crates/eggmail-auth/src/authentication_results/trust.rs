use crate::authentication_results::model::AuthenticationResults;
use crate::authentication_results::parser::read_authserv_id;

pub fn should_remove_on_ingress(field_body: &str, own_authserv_ids: &[impl AsRef<str>]) -> bool {
    read_authserv_id(field_body).map_or(true, |id| contains(own_authserv_ids, &id))
}

pub fn select_trusted<'a>(
    field_bodies: impl IntoIterator<Item = &'a str>,
    trusted_authserv_ids: &[impl AsRef<str>],
) -> Vec<AuthenticationResults> {
    field_bodies
        .into_iter()
        .filter_map(|body| body.parse::<AuthenticationResults>().ok())
        .filter(|results| contains(trusted_authserv_ids, &results.authserv_id))
        .collect()
}

fn contains(ids: &[impl AsRef<str>], id: &str) -> bool {
    ids.iter().any(|known| plain(known.as_ref()).eq_ignore_ascii_case(plain(id)))
}

fn plain(id: &str) -> &str {
    id.trim().trim_end_matches('.')
}
