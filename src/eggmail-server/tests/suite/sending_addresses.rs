use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use serde_json::{Value, json};

use crate::api_rig::{ApiRig, one_with, texts_of};

const ADDRESSES: &str = "/api/v1/admin/sending-addresses";

on_both_stores! {
    async fn a_company_gets_an_address_of_its_own(store) {
        let rig = ApiRig::new(store).await;
        let root = rig.signed_in("root").await;
        let address = json!({ "name": "Second", "address": "198.51.100.20", "hostName": "Out2.example.com" });
        let made = root.post(ADDRESSES, address.clone()).await.is_created();
        assert_eq!((made.string("hostName"), &made["enabled"]), ("out2.example.com", &json!(true)));
        assert_eq!(made["isOnThisServer"], json!(false));
        root.post(ADDRESSES, address).await.is_problem(ErrorCode::Conflict);

        let acme = ids::compact(rig.acme.id);
        let choice = format!("/api/v1/admin/tenants/{acme}/sending-address");
        assert_eq!(root.get(&choice).await.is_ok()["sendingAddressId"], Value::Null);
        let refreshes = rig.server.route_refreshes.count();
        root.put(&choice, json!({ "sendingAddressId": made.id() })).await.is_ok();
        assert!(rig.server.route_refreshes.count() > refreshes, "the delivery is told");
        let listed = root.get(ADDRESSES).await.is_ok();
        assert_eq!(one_with(&listed["items"], "name", "Second")["tenants"], json!([acme]));

        let path = format!("{ADDRESSES}/{}", made.id());
        let changed = json!({ "name": "Renamed", "address": "2001:db8::20", "hostName": "out2.example.com", "enabled": false });
        assert_eq!(root.put(&path, changed).await.is_ok().string("address"), "2001:db8::20");
        root.delete(&path).await.has_no_content();
        assert_eq!(root.get(&choice).await.is_ok()["sendingAddressId"], Value::Null, "the company falls back");
        assert!(root.get(ADDRESSES).await.is_ok().items().is_empty());
        let log = root.get("/api/v1/admin/audit").await.is_ok();
        assert!(texts_of(log.items(), "action").contains(&"sending-addresses.add"), "{log:?}");
    }
}

on_sqlite_store! {
    async fn only_the_operator_and_only_real_addresses(store) {
        let rig = ApiRig::new(store).await;
        rig.signed_in("alice").await.get(ADDRESSES).await.is_problem(ErrorCode::Forbidden);
        rig.signed_in("alice").await.get("/api/v1/admin/audit").await.is_problem(ErrorCode::Forbidden);
        let root = rig.signed_in("root").await;
        let unusable = json!({ "name": "", "address": "0.0.0.0", "hostName": "localhost" });
        root.post(ADDRESSES, unusable).await.is_invalid(&["name", "address", "hostName"]);
        let choice = format!("/api/v1/admin/tenants/{}/sending-address", ids::compact(rig.acme.id));
        let unknown = json!({ "sendingAddressId": ids::compact(ids::new_id()) });
        root.put(&choice, unknown).await.is_invalid(&["sendingAddressId"]);
    }
}
