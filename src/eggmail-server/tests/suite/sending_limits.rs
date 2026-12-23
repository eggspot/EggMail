use std::sync::Arc;

use eggmail_policy::{LimitSet, SendingLimits};
use eggmail_server::sending_limits::{PER_DAY_KEY, PER_HOUR_KEY, SendingLimitRefresh, options_of};
use eggmail_storage::records::{CounterScope, CounterWindow, Setting, Tenant};

use crate::settings_rig::valid;
use crate::stores::TestStore;

const FIRST_DAY_OF_WARM_UP: usize = 50;

fn refresh_of(store: &TestStore, settings: &[(&str, &str)]) -> SendingLimitRefresh {
    let settings = valid(settings).sending;
    SendingLimitRefresh {
        limits: SendingLimits::new(store.clock.clone(), options_of(&settings)),
        config: store.config.clone(),
        settings,
        log: store.log.clone(),
    }
}

async fn choose(store: &TestStore, tenant: &Tenant, key: &str, limit: &str) {
    let setting = Setting {
        key: key.to_owned(),
        tenant_id: Some(tenant.id),
        value_json: format!("\"{limit}\""),
        updated_at: store.now(),
    };
    store.config.set_setting(&setting).await.expect("the setting is saved");
}

async fn limits_of(refresh: &SendingLimitRefresh, tenant: &Tenant) -> LimitSet {
    refresh.refresh().await.expect("the limits are readable");
    let usage = refresh.limits.usage(tenant.id, None);
    let limit = |window: CounterWindow| {
        let of_tenant = usage.iter().find(|usage| (usage.scope, usage.window) == (CounterScope::Tenant, window));
        of_tenant.and_then(|usage| usage.limit)
    };
    LimitSet { per_hour: limit(CounterWindow::Hour), per_day: limit(CounterWindow::Day) }
}

on_both_stores! {
    async fn a_tenant_has_the_limits_chosen_for_it_and_every_other_tenant_the_default(store) {
        let acme = store.add_sending_tenant("Acme", "example.org").await;
        let globex = store.add_sending_tenant("Globex", "example.net").await;
        let refresh = refresh_of(&store, &[("Sending:TenantPerHour", "100"), ("Sending:TenantPerDay", "1000")]);
        let defaults = LimitSet { per_hour: Some(100), per_day: Some(1000) };
        let steps = [
            (PER_HOUR_KEY, "2", LimitSet { per_hour: Some(2), ..defaults }),
            (PER_DAY_KEY, "5", LimitSet { per_hour: Some(2), per_day: Some(5) }),
            (PER_HOUR_KEY, "0", LimitSet { per_day: Some(5), ..defaults }),
            (PER_DAY_KEY, "0", defaults),
            (PER_HOUR_KEY, "many", defaults),
        ];
        assert_eq!(limits_of(&refresh, &acme).await, defaults);
        for (key, limit, expected) in steps {
            choose(&store, &acme, key, limit).await;
            assert_eq!(limits_of(&refresh, &acme).await, expected, "{key} = {limit}");
            assert_eq!(limits_of(&refresh, &globex).await, defaults, "{key} = {limit}");
        }
    }

    async fn the_chosen_limits_are_enforced(store) {
        let acme = store.add_sending_tenant("Acme", "example.org").await;
        let globex = store.add_sending_tenant("Globex", "example.net").await;
        let refresh = refresh_of(&store, &[("Sending:TenantPerHour", "100")]);
        choose(&store, &acme, PER_HOUR_KEY, "2").await;
        refresh.refresh().await.expect("the limits are readable");
        let may_send = |tenant: &Tenant| refresh.limits.reserve(tenant.id, None, 1).is_allowed();
        assert_eq!([may_send(&acme), may_send(&acme), may_send(&acme)], [true, true, false]);
        assert!(may_send(&globex) && may_send(&globex) && may_send(&globex));
    }

    async fn a_new_domain_warms_up_only_when_that_is_switched_on(store) {
        let acme = store.add_sending_tenant("Acme", "example.org").await;
        let warming = refresh_of(&store, &[("Sending:WarmupEnabled", "true")]);
        warming.refresh().await.expect("the limits are readable");
        let domain = Some("example.org");
        assert!(warming.limits.reserve(acme.id, domain, FIRST_DAY_OF_WARM_UP).is_allowed());
        assert!(!warming.limits.reserve(acme.id, domain, 1).is_allowed());

        let ready = refresh_of(&store, &[]);
        ready.refresh().await.expect("the limits are readable");
        assert!(ready.limits.reserve(acme.id, domain, FIRST_DAY_OF_WARM_UP + 1).is_allowed());
    }

    async fn limits_that_cannot_be_read_keep_their_last_values_and_a_warning_is_logged(store) {
        let acme = store.add_sending_tenant("Acme", "example.org").await;
        let refresh = refresh_of(&store, &[]);
        choose(&store, &acme, PER_HOUR_KEY, "1").await;
        refresh.run_once().await;
        store.storage.close().await;
        refresh.run_once().await;
        assert!(refresh.limits.reserve(acme.id, None, 1).is_allowed());
        assert!(!refresh.limits.reserve(acme.id, None, 1).is_allowed());
        let logged = store.logged();
        let is_warning = |line: &String| line.starts_with("Warning sending: could not refresh sending limits");
        assert_eq!(logged.iter().filter(|line| is_warning(line)).count(), 1, "{logged:?}");
    }
}
