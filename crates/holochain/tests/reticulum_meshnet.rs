//! Pure-meshnet three-conductor tests over Reticulum.
//!
//! Every conductor builds its Reticulum node from its conductor config
//! (`ReticulumNode::from_config`, no injected node). There is no
//! bootstrap server, no relay server, no signal server and no mDNS:
//! conductors find each other only through Reticulum. An agent info
//! that does not fit an announce is announced as a stub, and receivers
//! fetch the full signed info over the space's link.
//!
//! Known difference from real conductors: the line and multicast tests
//! force full storage arcs (`declare_full_arcs`). Real conductors start
//! with an empty arc that grows over time; without the forced arcs the
//! line test reached consistency only after about 60 s here.
//! `meshnet_three_conductors_line_natural_arcs` (ignored) runs without
//! them.
//!
//! - `meshnet_three_conductors_line*`: A -- B -- C over TCP. B has only
//!   a `TcpServer` interface with Reticulum transport mode on. A and C
//!   each have only a `TcpClient` interface to B, so B is the only path
//!   between them. B installs no app: a B that held the DNA would gossip
//!   and could carry A's data to C at the Holochain layer, which would
//!   hide a broken Reticulum relay.
//! - `meshnet_three_conductors_line_relay_off` (ignored): the line test
//!   with B's transport mode off. C must not read A's entry.
//! - `meshnet_three_conductors_multicast` (Beechat, ignored): three
//!   conductors with only a `Udp` interface on one multicast group. It
//!   cannot be kept on loopback (see the test's doc comment).

#![cfg(feature = "transport-reticulum-any")]

use hdk::prelude::*;
use holochain::conductor::api::error::ConductorApiResult;
use holochain::prelude::DnaFile;
use holochain::sweettest::*;
use holochain::test_utils::inline_zomes::simple_create_read_zome;
use holochain_conductor_api::conductor::ReticulumInterfaceConfig;
use std::time::{Duration, Instant};

/// How long a reader gets to see the author's entry.
const READ_TIMEOUT: Duration = Duration::from_secs(120);

/// A localhost address on a port the OS reports as free.
///
/// The Reticulum TCP server interface binds inside its spawned task and
/// does not report the bound address, so the port is taken from a
/// listener that is closed again before the server binds it.
fn free_local_addr() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind port 0");
    listener.local_addr().expect("local_addr").to_string()
}

/// Start a conductor from `config` with no rendezvous server.
async fn start_conductor(config: SweetConductorConfig) -> SweetConductor {
    SweetConductor::create_with_defaults(config, None, None::<DynSweetRendezvous>).await
}

/// Assert that `conductor` runs with a pure-meshnet network config: the
/// kitsune2 config it was started with has a Reticulum transport with
/// exactly `interfaces`, no bootstrap, relay or signal URL, and mDNS off.
fn assert_pure_meshnet(
    name: &str,
    conductor: &SweetConductor,
    interfaces: &[ReticulumInterfaceConfig],
    enable_transport: bool,
) {
    // This is the config the p2p actor builds kitsune2 from
    // (`ConductorBuilder` passes `network.to_k2_config()` to it).
    let k2 = conductor.get_config().network.to_k2_config().unwrap();

    let reticulum = conductor
        .get_config()
        .network
        .reticulum
        .as_ref()
        .unwrap_or_else(|| panic!("{name}: no reticulum config"));
    assert_eq!(reticulum.interfaces, interfaces, "{name}: interfaces");
    assert_eq!(
        reticulum.beechat.retransmit,
        Some(enable_transport),
        "{name}: beechat.retransmit"
    );
    assert_eq!(
        reticulum.lxmf.transport_enabled,
        Some(enable_transport),
        "{name}: lxmf.transport_enabled"
    );
    assert_eq!(
        k2.get("reticulumTransport"),
        Some(&serde_json::to_value(reticulum).unwrap()),
        "{name}: k2 reticulumTransport block"
    );

    for module in ["coreBootstrap", "irohTransport", "tx5Transport"] {
        assert!(
            k2.get(module).is_none(),
            "{name}: k2 config has a {module} block: {k2}"
        );
    }
    assert_eq!(
        k2.pointer("/mdnsBootstrap/enabled"),
        Some(&serde_json::Value::Bool(false)),
        "{name}: mDNS must be off: {k2}"
    );

    // No URL of any kind (bootstrap serverUrl, relayUrl, signalUrl, ...)
    // anywhere in the kitsune2 config.
    let mut url_keys = Vec::new();
    collect_url_keys(&k2, "", &mut url_keys);
    assert!(
        url_keys.is_empty(),
        "{name}: k2 config has URL keys {url_keys:?}: {k2}"
    );
}

fn collect_url_keys(value: &serde_json::Value, path: &str, out: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                let path = format!("{path}/{key}");
                if key.to_lowercase().contains("url") {
                    out.push(path.clone());
                }
                collect_url_keys(value, &path, out);
            }
        }
        serde_json::Value::Array(items) => {
            for (i, value) in items.iter().enumerate() {
                collect_url_keys(value, &format!("{path}/{i}"), out);
            }
        }
        _ => {}
    }
}

/// Call `read` on `reader` until it returns the record at `hash`.
/// Returns false if that does not happen within `timeout`.
async fn read_within(
    name: &str,
    conductor: &SweetConductor,
    reader: &SweetCell,
    hash: &ActionHash,
    timeout: Duration,
) -> bool {
    let start = Instant::now();
    loop {
        // A get can fail while the reader knows no peers yet; retry.
        let record: ConductorApiResult<Option<Record>> = conductor
            .call_fallible(&reader.zome("simple"), "read", hash.clone())
            .await;
        match record {
            Ok(Some(_)) => {
                tracing::info!("{name} read the entry after {:?}", start.elapsed());
                return true;
            }
            Ok(None) => {}
            Err(e) => tracing::info!("{name} read failed: {e:?}"),
        }
        if start.elapsed() >= timeout {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[cfg(feature = "transport-reticulum-beechat")]
async fn await_read(name: &str, conductor: &SweetConductor, reader: &SweetCell, hash: &ActionHash) {
    assert!(
        read_within(name, conductor, reader, hash, READ_TIMEOUT).await,
        "{name} did not read the entry within {READ_TIMEOUT:?}"
    );
}

async fn simple_dna() -> DnaFile {
    SweetDnaFile::unique_from_inline_zomes(("simple", simple_create_read_zome()))
        .await
        .0
}

/// Declare a full storage arc for each cell's agent.
///
/// Holochain agents start with an empty storage arc that grows over
/// time. Without this, A holds C's ops only once its arc has grown,
/// which took about 58 s of the 60 s consistency window in local runs.
async fn declare_full_arcs(conductors: &[&SweetConductor], cells: &[&SweetCell]) {
    for (conductor, cell) in conductors.iter().zip(cells) {
        conductor
            .declare_full_storage_arcs(cell.cell_id().dna_hash())
            .await;
    }
}

/// A -- B -- C over TCP with B as the only Reticulum relay.
///
/// Returns whether C read A's entry within `timeout`. With `relay`
/// false, B runs with transport mode off; the negative control expects
/// C never to read the entry then. Forces full arcs and waits 60 s for
/// consistency.
async fn line(relay: bool, timeout: Duration) -> bool {
    line_with(relay, timeout, true, Duration::from_secs(60)).await
}

/// [`line`] with a choice of forced full arcs and consistency window.
async fn line_with(
    relay: bool,
    timeout: Duration,
    full_arcs: bool,
    consistency_window: Duration,
) -> bool {
    let b_addr = free_local_addr();
    let b_interfaces = vec![ReticulumInterfaceConfig::TcpServer {
        bind: b_addr.clone(),
    }];
    let client_interfaces = vec![ReticulumInterfaceConfig::TcpClient { target: b_addr }];

    // B first, so the clients' TCP connects find its listener.
    let conductor_b = start_conductor(SweetConductorConfig::reticulum_mesh(
        b_interfaces.clone(),
        relay,
    ))
    .await;
    let mut conductor_a = start_conductor(SweetConductorConfig::reticulum_mesh(
        client_interfaces.clone(),
        false,
    ))
    .await;
    let mut conductor_c = start_conductor(SweetConductorConfig::reticulum_mesh(
        client_interfaces.clone(),
        false,
    ))
    .await;

    assert_pure_meshnet("A", &conductor_a, &client_interfaces, false);
    assert_pure_meshnet("B", &conductor_b, &b_interfaces, relay);
    assert_pure_meshnet("C", &conductor_c, &client_interfaces, false);

    let dna_file = simple_dna().await;
    let (alice,) = conductor_a
        .setup_app("app", std::slice::from_ref(&dna_file))
        .await
        .unwrap()
        .into_tuple();
    let (carol,) = conductor_c
        .setup_app("app", &[dna_file])
        .await
        .unwrap()
        .into_tuple();
    if full_arcs {
        declare_full_arcs(&[&conductor_a, &conductor_c], &[&alice, &carol]).await;
    }

    let hash: ActionHash = conductor_a.call(&alice.zome("simple"), "create", ()).await;

    if !read_within("C", &conductor_c, &carol, &hash, timeout).await {
        return false;
    }
    let start = Instant::now();
    await_consistency_s(consistency_window, [&alice, &carol])
        .await
        .unwrap();
    tracing::info!("consistency reached after {:?}", start.elapsed());
    true
}

#[cfg(feature = "transport-reticulum-beechat")]
#[tokio::test(flavor = "multi_thread")]
async fn meshnet_three_conductors_line() {
    holochain_trace::test_run();
    assert!(
        line(true, READ_TIMEOUT).await,
        "C did not read A's entry within {READ_TIMEOUT:?}"
    );
}

/// The Beechat line test without forced full arcs, as real conductors
/// run: storage arcs start empty and grow. Consistency took about 60 s
/// in local runs, so the window is 180 s.
#[cfg(feature = "transport-reticulum-beechat")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "natural arc growth makes consistency take about 60 s; run with --ignored"]
async fn meshnet_three_conductors_line_natural_arcs() {
    holochain_trace::test_run();
    assert!(
        line_with(true, READ_TIMEOUT, false, Duration::from_secs(180)).await,
        "C did not read A's entry within {READ_TIMEOUT:?}"
    );
}

/// The line test on the LXMF backend.
#[cfg(all(
    feature = "transport-reticulum",
    not(feature = "transport-reticulum-beechat")
))]
#[tokio::test(flavor = "multi_thread")]
async fn meshnet_three_conductors_line_lxmf() {
    holochain_trace::test_run();
    assert!(
        line(true, READ_TIMEOUT).await,
        "C did not read A's entry within {READ_TIMEOUT:?}"
    );
}

/// Negative control for the line test: with B's transport mode off, A
/// and C have no path to each other, so C must not read A's entry.
/// Waits the full [`READ_TIMEOUT`].
#[tokio::test(flavor = "multi_thread")]
#[ignore = "negative control; waits the full read timeout"]
async fn meshnet_three_conductors_line_relay_off() {
    holochain_trace::test_run();
    assert!(
        !line(false, READ_TIMEOUT).await,
        "C read A's entry although B does not relay"
    );
}

/// Three conductors on one UDP multicast group.
///
/// Like kitsune2's `three_node_multicast_gossip_beechat`, this cannot be
/// kept on loopback: `ReticulumInterfaceConfig::Udp` has no field for
/// the network interface, and the Beechat UDP interface joins the group
/// on the default interface, using loopback only when that join fails.
/// On a host with a network card the test multicasts onto the LAN. An
/// IPv6 interface-local group (`ff01::/16`) fails with `ENODEV` on a
/// loopback-only host.
#[cfg(feature = "transport-reticulum-beechat")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a multicast route; run with --ignored"]
async fn meshnet_three_conductors_multicast() {
    holochain_trace::test_run();

    // Not used by kitsune2's reticulum_mesh tests (47341) or by the
    // Beechat fork's tests (47311-47315, 47201).
    let interfaces = vec![ReticulumInterfaceConfig::Udp {
        bind: "0.0.0.0:0".to_string(),
        group: Some("224.0.0.224:47351".to_string()),
    }];

    let mut conductors = Vec::new();
    for name in ["A", "B", "C"] {
        let conductor = start_conductor(SweetConductorConfig::reticulum_mesh(
            interfaces.clone(),
            false,
        ))
        .await;
        assert_pure_meshnet(name, &conductor, &interfaces, false);
        conductors.push(conductor);
    }

    let dna_file = simple_dna().await;
    let mut cells = Vec::new();
    for conductor in conductors.iter_mut() {
        let (cell,) = conductor
            .setup_app("app", std::slice::from_ref(&dna_file))
            .await
            .unwrap()
            .into_tuple();
        cells.push(cell);
    }
    declare_full_arcs(
        &conductors.iter().collect::<Vec<_>>(),
        &cells.iter().collect::<Vec<_>>(),
    )
    .await;

    let hash: ActionHash = conductors[0]
        .call(&cells[0].zome("simple"), "create", ())
        .await;

    await_read("B", &conductors[1], &cells[1], &hash).await;
    await_read("C", &conductors[2], &cells[2], &hash).await;
    await_consistency_s(60, &cells).await.unwrap();
}
