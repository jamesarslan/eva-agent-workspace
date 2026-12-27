//! How much the model of a saved account holds comes from the list of its service, also behind
//! Eva's relay.
use super::*;
use eva_harness::ContextBudget;
use eva_turns::{read_facts, ContextWindowStore, LaneModelOptions, WindowSource};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_window_of_a_saved_account_comes_from_the_list_of_its_service() {
    let scratch = Scratch::new();
    let (accounts, fixture) = scratch.accounts(0);
    let account = accounts.save(accounts.target("Demo", "").unwrap(), A).unwrap();
    let harness = crate::config::ChatEngine::Harness;
    Bridge::chat(accounts.clone(), &account, harness).await.unwrap();
    assert_eq!(*fixture.asked.lock().unwrap(), [[ENDPOINT, A, MODEL].map(str::to_string)]);

    let service = "https://listed.example.com/v1";
    let rec = crate::local::SharedProviderRecord {
        account_id: None, id: "listed".into(), label: "Listed".into(),
        provider: "openai_compat".into(), model: "demo-model".into(), base_url: service.into(), vault_slot: "lane:listed".into(),
        reasoning_effort: String::new(), created_at: String::new(), keyless: false, enabled: true,
    };
    crate::local::save_shared_provider(&accounts.db, "owner", &rec, A, false, false).unwrap();
    let list = json!({"data": [{"id": "demo-model", "context_length": 98_304}]});
    eva_turns::learn_facts(service, read_facts(&list));
    let bridge = Bridge::chat(accounts, &format!("shared:{}", rec.id), harness).await.unwrap();
    let lane = crate::local::bridge_lane(&bridge);
    let store = ContextWindowStore::for_turns(scratch.0.join("state"));
    let window = LaneModelOptions::default().context_for(&lane, "demo-model", &ContextBudget::default(), &store).window;
    assert_eq!((window.tokens, window.source), (98_304, WindowSource::Listed));
}
