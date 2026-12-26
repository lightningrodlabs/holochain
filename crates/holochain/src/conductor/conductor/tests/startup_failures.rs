//! One app that cannot start must not keep the conductor, and with it every
//! other app, from starting.

use crate::conductor::conductor::tests::{mk_dna, simple_create_entry_zome};
use crate::sweettest::*;
use hdk::prelude::*;
use holo_hash::fixt::DnaHashFixturator;
use holochain_conductor_api::CellInfo;
use holochain_types::prelude::*;
use matches::assert_matches;

const HEALTHY: &str = "healthy";
const BROKEN: &str = "broken";

/// Write an enabled app with one provisioned cell to the conductor state,
/// without running genesis for that cell.
async fn add_enabled_app_without_genesis(conductor: &SweetConductor, cell_id: &CellId) {
    let app = InstalledAppCommon::new(
        BROKEN.to_string(),
        cell_id.agent_pubkey().clone(),
        vec![(
            "role".to_string(),
            AppRoleAssignment::Primary(AppRolePrimary::new(cell_id.dna_hash().clone(), true, 0)),
        )],
        AppManifest::V0(AppManifestV0 {
            allow_deferred_memproofs: false,
            name: BROKEN.to_string(),
            description: None,
            roles: vec![],
            bootstrap_url: None,
            relay_url: None,
        }),
        Timestamp::now(),
    )
    .unwrap();
    conductor
        .raw_handle()
        .update_state(move |mut state| {
            state.add_app(app)?;
            state.get_app_mut(&BROKEN.to_string())?.status = AppStatus::Enabled;
            Ok(state)
        })
        .await
        .unwrap();
}

/// Write a clone cell to the state of an installed app, without running
/// genesis for it.
async fn add_clone_without_genesis(conductor: &SweetConductor, app_id: &str, clone: &CellId) {
    let app_id = app_id.to_string();
    let clone_dna_hash = clone.dna_hash().clone();
    conductor
        .raw_handle()
        .update_state(move |mut state| {
            let app = state.get_app_mut(&app_id)?;
            let role_name = app.role_assignments().keys().next().unwrap().clone();
            app.add_clone(&role_name, &clone_dna_hash)?;
            Ok(state)
        })
        .await
        .unwrap();
}

async fn app_status(conductor: &SweetConductor, app_id: &str) -> AppStatus {
    let state = conductor.raw_handle().get_state().await.unwrap();
    state.get_app(&app_id.to_string()).unwrap().status.clone()
}

async fn assert_can_create(conductor: &SweetConductor, cell: &SweetCell) {
    let _: ActionHash = conductor
        .call_fallible(&cell.zome(SweetInlineZomes::INTEGRITY), "create", ())
        .await
        .unwrap();
}

/// A conductor with one healthy app, and that app's only cell.
async fn conductor_with_healthy_app() -> (SweetConductor, SweetCell) {
    holochain_trace::test_run();
    let mut conductor = SweetConductor::standard().await;
    let (dna, _, _) = mk_dna((SweetInlineZomes::INTEGRITY, simple_create_entry_zome())).await;
    let app = conductor.setup_app(HEALTHY, [&dna]).await.unwrap();
    let (cell,) = app.into_tuple();
    (conductor, cell)
}

#[tokio::test(flavor = "multi_thread")]
async fn app_with_cell_without_genesis_is_disabled_at_startup() {
    let (mut conductor, healthy_cell) = conductor_with_healthy_app().await;

    // The DNA is registered, so the app fails when its cell is created.
    let (dna, _, _) = mk_dna(("zome", simple_create_entry_zome())).await;
    let cell_id = CellId::new(
        dna.dna_hash().clone(),
        SweetAgents::one(conductor.keystore()).await,
    );
    conductor
        .raw_handle()
        .register_dna_file(cell_id.clone(), dna)
        .await
        .unwrap();
    add_enabled_app_without_genesis(&conductor, &cell_id).await;

    conductor.shutdown().await;
    conductor.startup().await;

    assert_matches!(
        app_status(&conductor, BROKEN).await,
        AppStatus::Disabled(DisabledAppReason::Error(reason)) if reason.contains("genesis")
    );
    assert_eq!(app_status(&conductor, HEALTHY).await, AppStatus::Enabled);
    assert_can_create(&conductor, &healthy_cell).await;

    // The app keeps its reason for being disabled, and still does not block startup.
    conductor.shutdown().await;
    conductor.startup().await;
    assert_matches!(
        app_status(&conductor, BROKEN).await,
        AppStatus::Disabled(DisabledAppReason::Error(_))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn app_with_missing_dna_is_disabled_at_startup() {
    let (mut conductor, healthy_cell) = conductor_with_healthy_app().await;

    // The DNA is not registered, so the app fails when its ribosomes are loaded.
    let cell_id = CellId::new(
        ::fixt::fixt!(DnaHash),
        SweetAgents::one(conductor.keystore()).await,
    );
    add_enabled_app_without_genesis(&conductor, &cell_id).await;

    conductor.shutdown().await;
    conductor.startup().await;

    assert_matches!(
        app_status(&conductor, BROKEN).await,
        AppStatus::Disabled(DisabledAppReason::Error(_))
    );
    assert_eq!(app_status(&conductor, HEALTHY).await, AppStatus::Enabled);
    assert_can_create(&conductor, &healthy_cell).await;

    // The broken app has no DNA to describe, but the healthy app is still listed.
    let apps = conductor.list_apps(None).await.unwrap();
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].installed_app_id, HEALTHY);
}

#[tokio::test(flavor = "multi_thread")]
async fn clone_cell_without_genesis_is_removed_at_startup() {
    let (mut conductor, healthy_cell) = conductor_with_healthy_app().await;
    let role_name = healthy_cell.dna_hash().to_string();

    let good_clone = conductor
        .raw_handle()
        .create_clone_cell(
            &HEALTHY.to_string(),
            CreateCloneCellPayload {
                role_name,
                modifiers: DnaModifiersOpt::none().with_network_seed("good".to_string()),
                membrane_proof: None,
                name: None,
                init_properties: None,
            },
        )
        .await
        .unwrap();

    let (dna, _, _) = mk_dna(("zome", simple_create_entry_zome())).await;
    let broken_clone = CellId::new(dna.dna_hash().clone(), healthy_cell.agent_pubkey().clone());
    conductor
        .raw_handle()
        .register_dna_file(broken_clone.clone(), dna)
        .await
        .unwrap();
    add_clone_without_genesis(&conductor, HEALTHY, &broken_clone).await;

    conductor.shutdown().await;
    conductor.startup().await;

    // The app and its good clone keep running, only the broken clone is gone.
    assert_eq!(app_status(&conductor, HEALTHY).await, AppStatus::Enabled);
    let apps = conductor.list_apps(None).await.unwrap();
    let clones: Vec<CellId> = apps[0]
        .cell_info
        .values()
        .flatten()
        .filter_map(|info| match info {
            CellInfo::Cloned(clone) => Some(clone.cell_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(clones, vec![good_clone.cell_id]);
    assert!(!conductor
        .raw_handle()
        .running_cell_ids()
        .contains(&broken_clone));
    assert_can_create(&conductor, &healthy_cell).await;
}
