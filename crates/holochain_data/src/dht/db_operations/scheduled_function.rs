//! `DbRead<Dht>` / `DbWrite<Dht>` API for the `ScheduledFunction` table.

use super::super::inner::scheduled_function::{self, InsertScheduledFunction};
use crate::handles::{DbRead, DbWrite};
use crate::kind::Dht;
use holo_hash::{AgentPubKey, DnaHash};
use holochain_timestamp::Timestamp;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Which DNAs may hold scheduled-function rows, so that the scheduler can skip
/// a DNA that never scheduled anything without querying its database.
///
/// `true` means the DNA may hold rows: it is set on every write of a row and
/// never cleared. `false` means a check found no rows and nothing was written
/// since. A DNA with no entry has not been checked yet.
fn scheduling_dnas() -> &'static Mutex<HashMap<DnaHash, bool>> {
    static DNAS: OnceLock<Mutex<HashMap<DnaHash, bool>>> = OnceLock::new();
    DNAS.get_or_init(Default::default)
}

/// Record that `dna_hash` may hold scheduled-function rows.
pub(crate) fn mark_dna_scheduling(dna_hash: &DnaHash) {
    scheduling_dnas()
        .lock()
        .expect("scheduling_dnas poisoned")
        .insert(dna_hash.clone(), true);
}

impl DbRead<Dht> {
    /// Fetch persisted (non-ephemeral) scheduled-function rows for `author` whose
    /// `end_at` is before `now`. Returns `(zome_name, scheduled_fn, maybe_schedule_blob)` tuples.
    pub async fn get_expired_persisted_scheduled_functions(
        &self,
        author: &AgentPubKey,
        now: Timestamp,
    ) -> sqlx::Result<Vec<(String, String, Vec<u8>)>> {
        let mut conn = self.timed_conn().await?;
        scheduled_function::get_expired_persisted_scheduled_functions(&mut *conn, author, now).await
    }

    /// Return live scheduled-function rows for `author` at `now`.
    ///
    /// A row is "live" when `start_at <= now AND now <= end_at`. Returns
    /// `(zome_name, scheduled_fn, maybe_schedule_blob, ephemeral)` tuples.
    pub async fn get_live_scheduled_functions(
        &self,
        author: &AgentPubKey,
        now: Timestamp,
    ) -> sqlx::Result<Vec<(String, String, Vec<u8>, bool)>> {
        let mut conn = self.timed_conn().await?;
        scheduled_function::get_live_scheduled_functions(&mut *conn, author, now).await
    }

    /// Return `true` if the store holds any scheduled-function row, for any author.
    pub async fn any_scheduled_functions(&self) -> sqlx::Result<bool> {
        let mut conn = self.timed_conn().await?;
        scheduled_function::any_scheduled_functions(&mut *conn).await
    }

    /// Return `false` only if this DNA holds no scheduled-function row.
    ///
    /// The first call per DNA checks the database once. After that the answer
    /// comes from memory: every write of a row marks the DNA, so a DNA that
    /// never schedules anything costs no query.
    pub async fn may_have_scheduled_functions(&self) -> sqlx::Result<bool> {
        let dna_hash = self.identifier().dna_hash();
        if let Some(known) = scheduling_dnas()
            .lock()
            .expect("scheduling_dnas poisoned")
            .get(dna_hash)
        {
            return Ok(*known);
        }
        let any = self.any_scheduled_functions().await?;
        // A write that marked the DNA while the check ran wins over the check.
        Ok(*scheduling_dnas()
            .lock()
            .expect("scheduling_dnas poisoned")
            .entry(dna_hash.clone())
            .or_insert(any))
    }

    /// Return `true` if a scheduled-function row exists for the given
    /// `(author, zome_name, scheduled_fn)` tuple, regardless of liveness.
    pub async fn is_function_scheduled(
        &self,
        author: &AgentPubKey,
        zome_name: &str,
        scheduled_fn: &str,
    ) -> sqlx::Result<bool> {
        let mut conn = self.timed_conn().await?;
        scheduled_function::is_function_scheduled(&mut *conn, author, zome_name, scheduled_fn).await
    }

    /// Return live persisted (non-ephemeral) scheduled-function rows for
    /// `author` at `now`, ordered by `start_at ASC`.
    pub async fn get_live_persisted_scheduled_functions(
        &self,
        author: &AgentPubKey,
        now: Timestamp,
    ) -> sqlx::Result<Vec<(String, String, Vec<u8>)>> {
        let mut conn = self.timed_conn().await?;
        scheduled_function::get_live_persisted_scheduled_functions(&mut *conn, author, now).await
    }
}

impl DbWrite<Dht> {
    /// Upsert a scheduled-function row. Returns the number of rows written.
    pub async fn upsert_scheduled_function(
        &self,
        f: InsertScheduledFunction<'_>,
    ) -> sqlx::Result<u64> {
        mark_dna_scheduling(self.identifier().dna_hash());
        scheduled_function::upsert_scheduled_function(self.pool(), f).await
    }

    /// Upsert a scheduled-function row only when the existing row is persisted
    /// (non-ephemeral). An ephemeral replacement written at the same key is
    /// preserved. Returns the number of rows written.
    pub async fn upsert_persisted_scheduled_function(
        &self,
        f: InsertScheduledFunction<'_>,
    ) -> sqlx::Result<u64> {
        mark_dna_scheduling(self.identifier().dna_hash());
        scheduled_function::upsert_persisted_scheduled_function(self.pool(), f).await
    }

    /// Delete and return the live ephemeral scheduled-function rows for
    /// `author` at `now`.
    pub async fn take_live_ephemeral_scheduled_functions(
        &self,
        author: &AgentPubKey,
        now: Timestamp,
    ) -> sqlx::Result<Vec<(String, String, Vec<u8>)>> {
        scheduled_function::take_live_ephemeral_scheduled_functions(self.pool(), author, now).await
    }

    /// Delete the scheduled-function row for the given `(author, zome_name, scheduled_fn)` tuple.
    /// Returns the number of rows deleted.
    pub async fn delete_scheduled_function(
        &self,
        author: &AgentPubKey,
        zome_name: &str,
        scheduled_fn: &str,
    ) -> sqlx::Result<u64> {
        scheduled_function::delete_scheduled_function(self.pool(), author, zome_name, scheduled_fn)
            .await
    }

    /// Delete the persisted (non-ephemeral) scheduled-function row for the
    /// given `(author, zome_name, scheduled_fn)` tuple. Returns the number of
    /// rows deleted; an ephemeral replacement at the same key is preserved.
    pub async fn delete_persisted_scheduled_function(
        &self,
        author: &AgentPubKey,
        zome_name: &str,
        scheduled_fn: &str,
    ) -> sqlx::Result<u64> {
        scheduled_function::delete_persisted_scheduled_function(
            self.pool(),
            author,
            zome_name,
            scheduled_fn,
        )
        .await
    }

    /// Delete all live ephemeral scheduled-function rows for `author` whose
    /// `start_at` is at or before `now`. Returns the number of rows deleted.
    pub async fn delete_live_ephemeral_scheduled_functions(
        &self,
        author: &AgentPubKey,
        now: Timestamp,
    ) -> sqlx::Result<u64> {
        scheduled_function::delete_live_ephemeral_scheduled_functions(self.pool(), author, now)
            .await
    }

    /// Delete every ephemeral scheduled-function row, regardless of author or
    /// liveness. Returns the number of rows deleted.
    pub async fn delete_all_ephemeral_scheduled_functions(&self) -> sqlx::Result<u64> {
        scheduled_function::delete_all_ephemeral_scheduled_functions(self.pool()).await
    }
}
