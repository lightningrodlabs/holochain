//! [`SweetConductorConfig`] constructors for conductors that run over
//! Reticulum with nodes built from config (no injected node).

use super::SweetConductorConfig;
use holochain_conductor_api::conductor::{
    NetworkConfig, ReticulumInterfaceConfig, ReticulumTransportConfig,
};

impl SweetConductorConfig {
    /// Config for a conductor whose Reticulum node is built from config
    /// with the given interfaces and nothing else: no bootstrap server,
    /// no relay, no mDNS.
    ///
    /// `enable_transport` turns on Reticulum transport mode, so the node
    /// forwards packets and announces for other nodes. It sets
    /// `beechat.retransmit` and `lxmf.transport_enabled`; each backend
    /// reads only its own field.
    ///
    /// Announce and gossip intervals are short so tests converge quickly.
    pub fn reticulum_mesh(
        interfaces: Vec<ReticulumInterfaceConfig>,
        enable_transport: bool,
    ) -> Self {
        let mut reticulum = ReticulumTransportConfig {
            interfaces,
            announce_interval_s: 1,
            connect_timeout_s: 10,
            ..Default::default()
        };
        reticulum.beechat.retransmit = Some(enable_transport);
        reticulum.lxmf.transport_enabled = Some(enable_transport);

        let mut network = NetworkConfig::default()
            .with_gossip_initiate_interval_ms(1000)
            .with_gossip_initiate_jitter_ms(100)
            .with_gossip_min_initiate_interval_ms(100)
            .with_gossip_round_timeout_ms(10_000);
        network.reticulum = Some(reticulum);

        SweetConductorConfig::from(network)
    }
}
