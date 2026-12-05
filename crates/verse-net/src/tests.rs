use super::*;

/// An unreachable peer: a node with no other bootstrap would fall back to
/// the public DHT, and on CI (which has internet) the test would then run
/// against thousands of real nodes instead of our three.
const NOWHERE: &str =
    "/ip4/127.0.0.1/tcp/9/p2p/12D3KooWD3eckifWpRn9wQpMG9R9hX3sD158z7EqHWmweQAJU5SA";

fn local(server: bool, bootstrap: Vec<Multiaddr>) -> Net {
    let bootstrap = if bootstrap.is_empty() {
        vec![NOWHERE.parse().unwrap()]
    } else {
        bootstrap
    };
    Net::start(Config {
        listen: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
        bootstrap,
        dht_server: server,
        relay_server: server,
        trust_local: true,
        ..Config::default()
    })
    .unwrap()
}

fn wait<T>(net: &Net, secs: u64, mut f: impl FnMut(NetEvent) -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if let Some(ev) = net.recv_timeout(Duration::from_millis(200)) {
            if let Some(t) = f(ev) {
                return t;
            }
        }
    }
    let i = net.info();
    panic!(
        "timed out; connected {} relays {} external {:?}\n{}",
        i.connected,
        i.relays,
        i.external,
        i.log.join("\n")
    );
}

fn addr_of(net: &Net) -> Multiaddr {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(a) = net.listen_addrs().into_iter().next() {
            return a.with(Protocol::P2p(net.peer_id().unwrap()));
        }
        assert!(Instant::now() < end, "no listen address");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn contacts_find_each_other_through_the_dht() {
    // A tiny DHT: one always-on node (like a relay) and two users.
    let hub = local(true, vec![]);
    let hub_addr = addr_of(&hub);
    let anna = local(true, vec![hub_addr.clone()]);
    let boris = local(true, vec![hub_addr]);

    let anna_box = [7u8; 16];
    anna.announce(vec![anna_box]);
    // Give the announcement a moment to reach the hub.
    std::thread::sleep(Duration::from_secs(6));
    boris.want(vec![anna_box]);

    let b_link = wait(&boris, 60, |e| match e {
        NetEvent::LinkUp { link, initiator } => {
            assert!(initiator);
            Some(link)
        }
        _ => None,
    });
    let a_link = wait(&anna, 30, |e| match e {
        NetEvent::LinkUp { link, initiator } => {
            assert!(!initiator);
            Some(link)
        }
        _ => None,
    });

    boris.send(b_link, b"privet".to_vec());
    let got = wait(&anna, 10, |e| match e {
        NetEvent::LinkData { link, data } if link == a_link => Some(data),
        _ => None,
    });
    assert_eq!(got, b"privet");

    anna.send(a_link, vec![9; 100_000]);
    let got = wait(&boris, 10, |e| match e {
        NetEvent::LinkData { link, data } if link == b_link => Some(data),
        _ => None,
    });
    assert_eq!(got.len(), 100_000);

    anna.close(a_link);
    wait(&boris, 10, |e| {
        matches!(e, NetEvent::LinkDown { link } if link == b_link).then_some(())
    });
}

#[test]
fn mailbox_keys_are_multihashes() {
    let k = mailbox_key(&[1; 16]);
    assert_eq!(&k.as_ref()[..2], &[0x12, 0x20]);
    assert_eq!(k.as_ref().len(), 34);
    assert_ne!(k, mailbox_key(&[2; 16]));
}

#[test]
fn public_addresses() {
    let p = |s: &str| is_public(&s.parse().unwrap());
    assert!(p("/ip4/8.8.8.8/tcp/1"));
    assert!(!p("/ip4/192.168.1.5/tcp/1"));
    assert!(!p("/ip4/100.64.0.1/tcp/1"));
    assert!(!p("/ip4/127.0.0.1/tcp/1"));
    assert!(p("/ip6/2001:db8::1/udp/1/quic-v1"));
    assert!(!p("/ip6/fe80::1/tcp/1"));
}

#[test]
fn unreachable_contact_is_reached_through_a_relay() {
    let hub = local(true, vec![]);
    let hub_addr = addr_of(&hub);
    // Anna is a phone behind NAT: a DHT client that only publishes the
    // address the relay gives her.
    let anna = local(false, vec![hub_addr.clone()]);
    let boris = local(false, vec![hub_addr]);
    let anna_box = [3u8; 16];
    anna.announce(vec![anna_box]);
    wait(&anna, 30, |e| match e {
        NetEvent::Status(s) if s.relays > 0 => Some(()),
        _ => None,
    });
    std::thread::sleep(Duration::from_secs(6));
    boris.want(vec![anna_box]);
    let b_link = wait(&boris, 60, |e| match e {
        NetEvent::LinkUp { link, .. } => Some(link),
        _ => None,
    });
    let a_link = wait(&anna, 30, |e| match e {
        NetEvent::LinkUp { link, .. } => Some(link),
        _ => None,
    });
    boris.send(b_link, b"via relay".to_vec());
    let got = wait(&anna, 10, |e| match e {
        NetEvent::LinkData { link, data } if link == a_link => Some(data),
        _ => None,
    });
    assert_eq!(got, b"via relay");
}

#[test]
fn understands_rsa_peers() {
    // The public bootstrap nodes (Qm… ids) have RSA keys. Without the "rsa"
    // feature their Noise handshake fails and we never join the DHT.
    let key = identity::PublicKey::try_decode_protobuf(include_bytes!("test_rsa_pub.pb")).unwrap();
    let id = key.to_peer_id().to_string();
    assert!(id.starts_with("Qm"), "{id}");
    for a in DEFAULT_BOOTSTRAP {
        let a: Multiaddr = a.parse().unwrap();
        assert!(matches!(a.iter().last(), Some(Protocol::P2p(_))));
    }
}

#[test]
fn contact_who_comes_online_later_is_found_soon() {
    // Boris looks first and misses; Anna announces afterwards. The retry
    // backoff must find her well before the 90 s full lookup interval.
    let hub = local(true, vec![]);
    let hub_addr = addr_of(&hub);
    let anna = local(true, vec![hub_addr.clone()]);
    let boris = local(true, vec![hub_addr]);
    let anna_box = [5u8; 16];
    std::thread::sleep(Duration::from_secs(2));
    boris.want(vec![anna_box]);
    std::thread::sleep(Duration::from_secs(6));
    anna.announce(vec![anna_box]);
    wait(&boris, 45, |e| {
        matches!(e, NetEvent::LinkUp { .. }).then_some(())
    });
}
