use std::sync::atomic::{AtomicUsize, Ordering};

use ccusage_core::{
    PricingMap,
    pricing::{FetchCatalogue, set_json_fetcher},
};

#[test]
fn only_online_reports_can_refresh_or_reuse_live_catalogues() {
    static LITELLM: AtomicUsize = AtomicUsize::new(0);
    static MODELS_DEV: AtomicUsize = AtomicUsize::new(0);

    ccusage_test_support::install_pricing_snapshots();
    set_json_fetcher(&|FetchCatalogue { request, load }: FetchCatalogue<'_>| {
        let body = match request.url() {
            "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json" =>
            {
                LITELLM.fetch_add(1, Ordering::Relaxed);
                r#"{"fixture-primary":{"input_cost_per_token":7,"output_cost_per_token":8}}"#
            }
            "https://models.dev/api.json" => {
                MODELS_DEV.fetch_add(1, Ordering::Relaxed);
                r#"{"openai":{"models":{"fixture-secondary":{
                    "cost":{"input":3,"output":4},"limit":{"context":42}
                }}}}"#
            }
            _ => panic!("unexpected pricing source"),
        };
        assert!(load(body));
        Ok(())
    });
    let attempts = || {
        (
            LITELLM.load(Ordering::Relaxed),
            MODELS_DEV.load(Ordering::Relaxed),
        )
    };
    let check_local = |prices: PricingMap| {
        assert!(prices.find("fixture-primary").is_none());
        assert!(prices.context_limit("fixture-secondary").is_none());
    };

    check_local(PricingMap::load_embedded());
    check_local(PricingMap::load_with_overrides(true, true, []));
    assert_eq!(attempts(), (0, 0));

    let online = PricingMap::load_with_overrides(false, false, []);
    assert_eq!(online.find("fixture-primary").unwrap().input, 7.0);
    assert_eq!(attempts(), (1, 0));
    check_local(PricingMap::load_with_overrides(true, false, []));
    assert_eq!(attempts(), (1, 0));

    assert_eq!(online.context_limit("fixture-secondary"), Some(42));
    assert_eq!(attempts(), (1, 1));
    let again = PricingMap::load_with_overrides(false, true, []);
    assert_eq!(again.context_limit("fixture-secondary"), Some(42));
    check_local(PricingMap::load_embedded());
    check_local(PricingMap::load_with_overrides(true, false, []));
    assert_eq!(attempts(), (1, 1));
}
