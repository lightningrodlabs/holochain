//! Starting the enabled apps while the conductor starts up.
//!
//! An app that cannot start is disabled with the error as the reason, so that
//! it does not keep the conductor and every other app from starting.

use super::*;
use crate::core::workflow::GenesisWorkspace;

impl Conductor {
    /// Remove enabled clone cells that never completed genesis from the conductor state.
    ///
    /// Such a cell has no source chain, so there is no data to lose, and an app that
    /// contains one cannot start. A `create_clone_cell` call whose genesis failed left
    /// one behind in Holochain versions before 0.7.2.
    pub(super) async fn remove_clone_cells_without_genesis(&self) -> ConductorResult<()> {
        let state = self.get_state().await?;
        let mut removed_cells = Vec::new();
        for (app_id, app) in state.enabled_apps() {
            for (clone_id, cell_id) in app.clone_cells() {
                match self.has_genesis(&cell_id).await {
                    Ok(true) => continue,
                    Ok(false) => {}
                    // Starting the app hits the same error and disables the app.
                    Err(err) => {
                        tracing::error!(?err, ?cell_id, "Failed to check a clone cell for genesis");
                        continue;
                    }
                }
                tracing::error!(
                    %app_id,
                    %clone_id,
                    ?cell_id,
                    "Removing a clone cell that never completed genesis"
                );
                self.update_state({
                    let app_id = app_id.clone();
                    let clone_id = clone_id.clone();
                    move |mut state| {
                        let app = state.get_app_mut(&app_id)?;
                        app.disable_clone_cell(&clone_id)?;
                        app.delete_clone_cell(&clone_id)?;
                        Ok(state)
                    }
                })
                .await?;
                if let Err(err) = self
                    .spaces
                    .conductor_store
                    .delete_init_properties(app_id, &clone_id.to_string())
                    .await
                {
                    tracing::error!(
                        ?err,
                        "Failed to delete init properties of a removed clone cell"
                    );
                }
                removed_cells.push(cell_id);
            }
        }

        if !removed_cells.is_empty() {
            // The cells are out of the state, so leftover files do not affect startup.
            if let Err(err) = self.delete_cell_databases(removed_cells).await {
                tracing::error!(?err, "Failed to delete databases of removed clone cells");
            }
        }
        Ok(())
    }

    /// Load the ribosomes of every enabled app, and disable the apps for which that fails.
    pub(super) async fn load_ribosomes_or_disable_apps(&self) -> ConductorResult<()> {
        let state = self.get_state().await?;
        for (app_id, app) in state.enabled_apps() {
            if let Err(err) = self.load_wasms_into_ribosome_for_app(app).await {
                self.disable_app_that_failed_to_start(app_id, &err).await?;
            }
        }
        Ok(())
    }

    /// Create the cells of every enabled app, and disable the apps for which that fails.
    pub(super) async fn start_enabled_apps_or_disable(self: Arc<Self>) -> ConductorResult<()> {
        let state = self.get_state().await?;
        for (app_id, app) in state.enabled_apps() {
            let config_override = Self::p2p_config_overrides(&app.manifest);
            if let Err(err) = self
                .clone()
                .create_cells_and_startup(app.all_enabled_cells(), config_override)
                .await
            {
                self.disable_app_that_failed_to_start(app_id, &err).await?;
            }
        }
        Ok(())
    }

    /// The app has no running cells of its own, so only the state changes. `disable_app`
    /// is not used here, because it also stops cells that another running app shares.
    async fn disable_app_that_failed_to_start(
        &self,
        app_id: &InstalledAppId,
        err: &ConductorError,
    ) -> ConductorResult<()> {
        tracing::error!(?err, %app_id, "DISABLING an app because it failed to start");
        let app_id = app_id.clone();
        let reason = DisabledAppReason::Error(err.to_string());
        self.update_state(move |mut state| {
            state.get_app_mut(&app_id)?.status = AppStatus::Disabled(reason);
            Ok(state)
        })
        .await?;
        Ok(())
    }

    async fn has_genesis(&self, cell_id: &CellId) -> ConductorResult<bool> {
        let dht_store = self.get_or_create_dht_store(cell_id.dna_hash())?;
        Ok(GenesisWorkspace::new(dht_store)
            .has_genesis(cell_id.agent_pubkey().clone())
            .await?)
    }
}
