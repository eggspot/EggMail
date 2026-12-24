use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const PROTOCOL_PACKAGES: [&str; 15] = [
    "eggmail-auth",
    "eggmail-calendar",
    "eggmail-core",
    "eggmail-dav",
    "eggmail-dkim",
    "eggmail-dns",
    "eggmail-dsn",
    "eggmail-imap-server",
    "eggmail-import",
    "eggmail-mime",
    "eggmail-smtp-client",
    "eggmail-smtp-protocol",
    "eggmail-smtp-server",
    "eggmail-tls",
    "eggmail-webauthn",
];
const PACKAGES_PROTOCOLS_MAY_USE: [&str; 17] = [
    "aws-lc-rs",
    "base64",
    "bytes",
    "encoding_rs",
    "flate2",
    "idna",
    "jiff-tzdb",
    "memchr",
    "quick-xml",
    "rustls",
    "serde",
    "serde_json",
    "socket2",
    "time",
    "tokio",
    "tokio-rustls",
    "uuid",
];
const DEVELOPMENT_PACKAGES: [&str; 3] = ["eggmail-bench", "eggmail-fuzz-targets", "eggmail-testkit"];
const SHIPPED_PACKAGE: &str = "eggmail-server";

struct Workspace(BTreeMap<String, Package>);

struct Package {
    manifest: PathBuf,
    dependencies: BTreeSet<String>,
}

impl Workspace {
    fn read() -> Self {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
        let output = Command::new(cargo)
            .args(["metadata", "--format-version", "1", "--no-deps", "--offline", "--manifest-path"])
            .arg(manifest)
            .output()
            .expect("cargo runs");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let metadata: Value = serde_json::from_slice(&output.stdout).expect("cargo writes JSON");
        let packages = metadata["packages"].as_array().expect("a list of packages");
        Self(packages.iter().map(|package| (text(&package["name"]), Package::of(package))).collect())
    }

    fn package(&self, name: &str) -> &Package {
        self.0.get(name).unwrap_or_else(|| panic!("{name} is not in the workspace"))
    }

    fn shipped(&self) -> BTreeSet<&str> {
        let mut shipped = BTreeSet::new();
        let mut waiting = vec![SHIPPED_PACKAGE];
        while let Some(name) = waiting.pop() {
            if let Some((name, package)) = self.0.get_key_value(name)
                && shipped.insert(name.as_str())
            {
                waiting.extend(package.dependencies.iter().map(String::as_str));
            }
        }

        shipped
    }
}

impl Package {
    fn of(package: &Value) -> Self {
        let dependencies = package["dependencies"].as_array().expect("a list of dependencies").iter();
        let dependencies = dependencies.filter(|dependency| dependency["kind"] != "dev");
        Self {
            manifest: PathBuf::from(text(&package["manifest_path"])),
            dependencies: dependencies.map(|dependency| text(&dependency["name"])).collect(),
        }
    }
}

fn text(value: &Value) -> String {
    value.as_str().expect("a text").to_owned()
}

#[test]
fn protocol_packages_use_only_each_other_and_the_agreed_libraries() {
    let workspace = Workspace::read();
    for name in PROTOCOL_PACKAGES {
        let is_not_agreed = |used: &&String| {
            !PROTOCOL_PACKAGES.contains(&used.as_str()) && !PACKAGES_PROTOCOLS_MAY_USE.contains(&used.as_str())
        };
        let others: Vec<_> = workspace.package(name).dependencies.iter().filter(is_not_agreed).collect();
        assert!(others.is_empty(), "{name} uses {others:?}; decision 135 lists what it may use");
    }
}

#[test]
fn every_agreed_library_is_used_by_a_protocol_package() {
    let workspace = Workspace::read();
    let packages = PROTOCOL_PACKAGES.map(|name| &workspace.package(name).dependencies);
    for library in PACKAGES_PROTOCOLS_MAY_USE {
        assert!(packages.iter().any(|used| used.contains(library)), "nothing uses {library} any more");
    }
}

#[test]
fn the_server_ships_no_development_package() {
    let workspace = Workspace::read();
    let shipped = workspace.shipped();
    for name in DEVELOPMENT_PACKAGES {
        workspace.package(name);
        assert!(!shipped.contains(name), "{SHIPPED_PACKAGE} ships {name}");
    }
}

#[test]
fn every_package_is_shipped_or_named_as_a_development_package() {
    let workspace = Workspace::read();
    let shipped = workspace.shipped();
    let unused: Vec<_> = workspace.0.keys().filter(|name| !shipped.contains(name.as_str())).collect();
    assert_eq!(unused, DEVELOPMENT_PACKAGES);
}

#[test]
fn every_package_follows_the_lints_of_the_workspace() {
    for (name, package) in Workspace::read().0 {
        let manifest = std::fs::read_to_string(&package.manifest).expect("a readable manifest").replace('\r', "");
        assert!(manifest.contains("\n[lints]\nworkspace = true\n"), "{name} does not take the workspace lints");
    }
}
