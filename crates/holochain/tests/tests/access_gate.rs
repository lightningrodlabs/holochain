//! Helpers for tests that run behind the hello/PoK access gate.

use holochain::sweettest::SweetConductor;
use holochain::test_utils::retry_fn_until_timeout;
use holochain_types::prelude::DnaHash;
use kitsune2_api::{AccessDecision, PeerAccess};

/// Waits until every conductor holds a granted access decision for a peer in the DNA's space.
///
/// The access gate drops traffic that is sent before the hello handshake grants access. A test
/// that sends directly after it exchanges peer infos must wait here first.
pub async fn await_access_grants<'a>(
    conductors: impl IntoIterator<Item = &'a SweetConductor>,
    dna_hash: &DnaHash,
) {
    for conductor in conductors {
        let space = conductor
            .holochain_p2p()
            .test_kitsune()
            .space(dna_hash.to_k2_space(), None)
            .await
            .unwrap();
        retry_fn_until_timeout(
            || async {
                space
                    .peer_store()
                    .get_all()
                    .await
                    .unwrap()
                    .into_iter()
                    .filter_map(|info| info.url.clone())
                    .any(|url| {
                        matches!(
                            space.peer_access_state().get_access_decision(url),
                            Ok(Some(PeerAccess {
                                decision: AccessDecision::Granted,
                                ..
                            }))
                        )
                    })
            },
            Some(30_000),
            Some(10),
        )
        .await
        .expect("hello/PoK access was not granted");
    }
}
