use std::path::{Path, PathBuf};

use http::Method;

use crate::api_rig::{Answer, Client};

pub(crate) const API: &str = "/api/v1";
const METHODS: [Method; 5] = [Method::GET, Method::POST, Method::PUT, Method::PATCH, Method::DELETE];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Route {
    pub(crate) method: String,
    pub(crate) path: String,
}

impl Route {
    pub(crate) fn method(&self) -> Method {
        self.method.parse().expect("a method")
    }

    pub(crate) fn with_ids(&self, id: &str) -> String {
        let fill = |segment: &str| if segment.starts_with('{') { id.to_owned() } else { segment.to_owned() };
        self.path.split('/').map(fill).collect::<Vec<_>>().join("/")
    }

    pub(crate) async fn call(&self, client: &Client, id: &str) -> Answer {
        let (method, path) = (self.method(), self.with_ids(id));
        match method {
            Method::POST | Method::PUT | Method::PATCH => client.send_json(method, &path, "{}").await,
            _ => client.send(method, &path, None, bytes::Bytes::new()).await,
        }
    }

    fn without_names(&self) -> Self {
        Self { method: self.method.clone(), path: self.with_ids("{}") }
    }
}

pub(crate) fn repository() -> PathBuf {
    let package = Path::new(env!("CARGO_MANIFEST_DIR"));
    package.ancestors().nth(2).expect("the package is two folders below the repository").to_owned()
}

pub(crate) fn documented_routes() -> Vec<Route> {
    let documentation = std::fs::read_to_string(repository().join("docs/api.md")).expect("the document can be read");
    let index = documentation.split_once("\n## Route index").expect("the document has a route index").1;
    let index = index.split("\n## ").next().unwrap_or_default();
    let to_route = |line: &str| {
        let mut cells = line.strip_prefix("| `")?.split('`');
        let (method, path) = (cells.next()?, cells.nth(1)?);
        Some(Route { method: method.to_owned(), path: path.to_owned() })
    };
    index.lines().filter_map(to_route).collect()
}

fn routes_in(source: &str) -> Vec<Route> {
    let mut routes = Vec::new();
    for call in source.split(".route(").skip(1) {
        let quoted = call.trim_start().strip_prefix('"').expect("a route begins with its path");
        let (path, rest) = quoted.split_once('"').expect("a path ends with a quote");
        let handlers = rest.lines().take(2).collect::<Vec<_>>().join(" ");
        for method in METHODS {
            let name = method.as_str().to_lowercase();
            if handlers.contains(&format!(" {name}(")) || handlers.contains(&format!(").{name}(")) {
                routes.push(Route { method: method.to_string(), path: path.to_owned() });
            }
        }
    }

    routes
}

fn sources_below(directory: &Path, sources: &mut Vec<String>) {
    for entry in std::fs::read_dir(directory).expect("the folder can be read") {
        let path = entry.expect("the entry can be read").path();
        if path.is_dir() {
            sources_below(&path, sources);
        } else {
            sources.push(std::fs::read_to_string(&path).expect("a source file is text"));
        }
    }
}

fn mapped_routes() -> Vec<Route> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = vec![std::fs::read_to_string(directory.join("api.rs")).expect("the source can be read")];
    sources_below(&directory.join("api"), &mut sources);
    sources.iter().flat_map(|source| routes_in(source)).collect()
}

#[test]
fn every_route_of_the_server_is_in_the_route_index() {
    let documented: Vec<_> = documented_routes().iter().map(Route::without_names).collect();
    let mut distinct = documented.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), documented.len(), "a route is listed twice");

    let mapped: Vec<_> = mapped_routes().iter().map(Route::without_names).collect();
    assert!(mapped.len() >= 90, "only {} routes were found", mapped.len());
    let is_documented = |route: &&Route| {
        [API.to_owned(), format!("{API}/admin"), "/scim/v2".to_owned(), String::new()].iter().any(|prefix| {
            documented.contains(&Route { method: route.method.clone(), path: format!("{prefix}{}", route.path) })
        })
    };
    let missing: Vec<_> = mapped.iter().filter(|route| !is_documented(route)).collect();
    assert!(missing.is_empty(), "missing from the route index: {missing:?}");
    assert_eq!(mapped.len(), documented.len());
}

on_sqlite_store! {
    async fn every_documented_route_answers(store) {
        let rig = crate::api_rig::ApiRig::new(store).await;
        for route in documented_routes() {
            let answer = route.call(&rig.anonymous(), "ffffffffffffffffffffffffffffffff").await;
            assert!(!answer.text().contains("No endpoint"), "{route:?} is documented but not mapped");
        }
    }
}
