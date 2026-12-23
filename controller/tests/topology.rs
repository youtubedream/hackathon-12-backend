use santa_controller::topology::{ApiConfig, ChildConfig, RouterConfig, Topology};
use serde_json::{Value, json};
use std::process::Command;

#[test]
fn schema_and_runtime_default_match() {
    let schema: Value =
        serde_json::from_str(include_str!("../schemas/topology.schema.json")).unwrap();
    assert_eq!(
        schema,
        serde_json::to_value(schemars::schema_for!(Topology)).unwrap()
    );
    let demo = Topology::demo().unwrap();
    assert_eq!(demo.hops("child")["api"].1, 2);
    assert!(demo.routes().is_empty());
    assert!(Topology::default().validate().is_ok());
}

#[test]
fn live_edits_allow_disconnected_hosts_and_cascade_wire_removal() {
    let mut t = Topology::demo().unwrap();
    t.children.insert(
        "alice".into(),
        ChildConfig {
            target: "api".into(),
            wish: "絵本".into(),
        },
    );
    t.routers.insert(
        "north".into(),
        RouterConfig {
            ipv4_forwarding: true,
        },
    );
    assert!(t.validate().is_ok());
    assert!(t.hops("alice").is_empty());
    t.connect("uplink", "router", "north").unwrap();
    t.connect("l1", "alice", "north").unwrap();
    let alice = t.links["l1"].a.address;
    assert_eq!(t.hops("alice")["api"].1, 3);
    assert_eq!(
        t.routes()[&("router".into(), alice)],
        t.links["uplink"].b.address
    );
    let north = t.routes_for("north");
    assert_eq!(
        north[&t.links["api-lan"].a.address],
        t.links["uplink"].a.address
    );
    assert!(!north.contains_key(&alice));
    t.routers.get_mut("north").unwrap().ipv4_forwarding = false;
    assert!(t.routes_for("router").is_empty());
    assert!(!t.hops("alice").contains_key("api"));
    t.remove_node("north").unwrap();
    assert_eq!(t.links, Topology::demo().unwrap().links);
    assert!(t.routes().is_empty());
    assert!(t.children.contains_key("alice"));
}

#[test]
fn invalid_links_do_not_mutate_the_network() {
    let mut t = Topology::demo().unwrap();
    let before = t.clone();
    for (name, a, b) in [
        ("x", "child", "router"),
        ("bad", "missing", "router"),
        ("cycle", "router", "router"),
        ("api-lan", "child", "api"),
    ] {
        assert!(t.connect(name, a, b).is_err());
        assert_eq!(t, before);
    }
    t.apis
        .insert("router".into(), ApiConfig { listen_port: 9000 });
    assert!(t.validate().is_err());
}

#[test]
fn rejects_unsafe_names_and_inconsistent_addresses() {
    fn invalid(edit: impl FnOnce(&mut Topology)) {
        let mut g = Topology::demo().unwrap();
        edit(&mut g);
        assert!(g.validate().is_err());
    }
    invalid(|t| t.links.get_mut("api-lan").unwrap().b.name = "../x".into());
    invalid(|t| t.links.get_mut("api-lan").unwrap().b.name = "to-child".into());
    invalid(|t| t.links.get_mut("api-lan").unwrap().prefix_length = 0);
    invalid(|t| t.links.get_mut("api-lan").unwrap().a.address = "10.0.0.5".parse().unwrap());
    invalid(|t| t.links.get_mut("api-lan").unwrap().a.address = "192.168.1.255".parse().unwrap());
    assert!(serde_json::from_value::<Topology>(json!({"shell":"no"})).is_err());
}

#[test]
fn cli_edits_a_runtime_file_and_rejects_invalid_writes() {
    let dir = std::env::temp_dir().join(format!("santa-live-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("topology.json");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_santa-controller"))
            .arg("file")
            .arg(&path)
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(run(&["add", "api", "santa", "9090"]));
    assert!(run(&["add", "child", "alice", "santa", "train"]));
    assert!(run(&["connect", "cable", "alice", "santa"]));
    let first = Topology::read(&path).unwrap();
    assert_eq!(first.hops("alice")["santa"].1, 1);
    assert!(!run(&["add", "api", "alice", "8080"]));
    assert_eq!(first, Topology::read(&path).unwrap());
    assert!(run(&["disconnect", "cable"]));
    assert!(run(&["remove", "alice"]));
    assert!(Topology::read(&path).unwrap().children.is_empty());
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

fn equipment_lab() -> Topology {
    serde_json::from_value(json!({
        "children":{"alice":{"target":"api","wish":"train"}},
        "routers":{"router":{"ipv4Forwarding":true}},
        "apis":{"api":{"listenPort":8080}},
        "equipment":{
            "sw":"switch", "tower":"radio", "fw":"firewall", "resolver":"dns",
            "west":"isp", "east":"isp", "pon":"olt", "split":"splitter",
            "exchange":"ix", "carrier":"transit"
        }
    }))
    .unwrap()
}

#[test]
fn ethernet_is_transparent_and_transit_counts_as_an_ip_hop() {
    let mut t = equipment_lab();
    for (i, pair) in [
        "alice", "tower", "split", "pon", "west", "exchange", "east", "sw", "fw", "router", "api",
    ]
    .windows(2)
    .enumerate()
    {
        t.connect(&format!("l{i}"), pair[0], pair[1]).unwrap();
    }
    t.connect("dns", "resolver", "sw").unwrap();
    let alice = t.links["l0"].a.address;
    let api = t.links["l9"].b.address;
    let west = t.links["l3"].b.address;
    assert_eq!(t.hops("alice")["api"], (west, 4));
    assert_eq!(t.hops("api")["alice"].1, 4);
    assert_eq!(t.hops("alice")["resolver"].1, 3);
    assert_eq!(t.host_routes("alice")[&api].via, Some(west));
    assert_eq!(t.host_routes("alice")[&west].via, None);
    assert_eq!(t.host_routes("west")[&t.links["l5"].b.address].via, None);
    assert_eq!(t.host_routes("west")[&alice].via, None);
    assert_eq!(t.routes_for("west")[&api], t.links["l5"].b.address);
    assert_eq!(t.routes_for("router")[&alice], t.links["l6"].a.address);
    t.remove_node("exchange").unwrap();
    assert!(!t.hops("alice").contains_key("api"));
    assert!(!t.host_routes("west").contains_key(&api));
    t.connect("a", "west", "carrier").unwrap();
    t.connect("b", "east", "carrier").unwrap();
    assert_eq!(t.hops("alice")["api"].1, 5);
    assert_eq!(t.hops("api")["alice"].1, 5);
    t.routers.get_mut("router").unwrap().ipv4_forwarding = false;
    assert!(!t.hops("alice").contains_key("api"));
    assert!(t.hops("alice").contains_key("resolver"));
}

#[test]
fn rejects_wrong_peers_occupied_ports_and_layer_two_loops() {
    let mut t = equipment_lab();
    for (a, b) in [
        ("exchange", "router"),
        ("alice", "carrier"),
        ("split", "sw"),
        ("router", "pon"),
        ("api", "west"),
        ("resolver", "fw"),
        ("alice", "resolver"),
        ("tower", "api"),
    ] {
        assert!(t.connect("bad", a, b).is_err(), "{a} to {b}");
        assert!(t.links.is_empty());
    }
    t.connect("a", "router", "fw").unwrap();
    t.connect("b", "fw", "sw").unwrap();
    t.connect("c", "sw", "resolver").unwrap();
    assert!(t.connect("full", "fw", "alice").is_err());
    assert!(t.connect("used", "router", "resolver").is_err());
    t.connect("d", "alice", "sw").unwrap();
    assert!(t.connect("flat", "sw", "api").is_err());
    t.equipment.insert(
        "other".into(),
        santa_controller::equipment::Equipment::Switch,
    );
    t.connect("e", "sw", "other").unwrap();
    assert!(t.connect("loop", "other", "sw").is_err());
    t.links.get_mut("e").unwrap().b.name = "br0".into();
    assert!(t.validate().is_err());
}

#[test]
fn access_ports_reserve_one_uplink_and_isolate_subscribers() {
    for (device, uplink, slots) in [("tower", "sw", 6), ("split", "pon", 8)] {
        let mut t = equipment_lab();
        for i in 0..slots {
            let id = format!("c{i}");
            t.children.insert(id.clone(), t.children["alice"].clone());
            t.connect(&id, &id, device).unwrap();
        }
        assert!(t.connect("extra", device, "alice").is_err());
        t.connect("up", device, uplink).unwrap();
        assert!(!t.hops("c0").contains_key("c1"));
        t.remove_node("c0").unwrap();
        assert!(t.connect("second", device, uplink).is_err());
        t.connect("new", device, "alice").unwrap();
    }
}
