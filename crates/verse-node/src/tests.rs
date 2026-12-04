use super::*;

const T0: i64 = 1_765_000_000_000;

fn node() -> Node {
    Node::open_in_memory(&StoreKey::from_bytes([1; 32]), T0).unwrap()
}

/// Two nodes joined by one simulated Bluetooth link.
struct Net {
    a: Node,
    b: Node,
    up: bool,
}

const LA: LinkId = 1; // link id as seen by `a`
const LB: LinkId = 2; // link id as seen by `b`

impl Net {
    fn new() -> Self {
        Net {
            a: node(),
            b: node(),
            up: false,
        }
    }

    fn befriend(&mut self) {
        self.a.set_name("Аня").unwrap();
        self.b.set_name("Боря").unwrap();
        let ca = self.a.my_card().unwrap();
        let cb = self.b.my_card().unwrap();
        self.a.add_contact(&cb, T0).unwrap();
        self.b.add_contact(&ca, T0).unwrap();
    }

    fn connect(&mut self, mtu: usize, now: i64) {
        self.up = true;
        self.b.link_up(LB, mtu, false).unwrap();
        self.a.link_up(LA, mtu, true).unwrap();
        self.pump(now);
    }

    fn disconnect(&mut self) {
        self.up = false;
        self.a.link_down(LA);
        self.b.link_down(LB);
        while self.a.poll_output().is_some() {}
        while self.b.poll_output().is_some() {}
    }

    /// Deliver bytes both ways until both sides are quiet.
    fn pump(&mut self, now: i64) {
        loop {
            let mut moved = false;
            while let Some(o) = self.a.poll_output() {
                moved = true;
                if self.up {
                    assert_eq!(o.link, LA);
                    self.b.link_data(LB, &o.data, now).unwrap();
                }
            }
            while let Some(o) = self.b.poll_output() {
                moved = true;
                if self.up {
                    assert_eq!(o.link, LB);
                    self.a.link_data(LA, &o.data, now).unwrap();
                }
            }
            if !moved {
                break;
            }
        }
    }
}

fn events(n: &mut Node) -> Vec<Event> {
    std::iter::from_fn(|| n.poll_event()).collect()
}

fn received(n: &mut Node) -> Vec<String> {
    events(n)
        .into_iter()
        .filter_map(|e| match e {
            Event::MessageReceived(m) => Some(String::from_utf8(m.body).unwrap()),
            _ => None,
        })
        .collect()
}

#[test]
fn chat_both_ways_with_receipts() {
    let mut net = Net::new();
    net.befriend();
    net.connect(185, T0);
    let ev = events(&mut net.a);
    assert!(ev.contains(&Event::PeerConnected {
        link: LA,
        peer: net.b.identity(),
        is_contact: true
    }));
    events(&mut net.b);

    let id = net
        .a
        .send_text(&net.b.identity(), "привет, Боря", T0)
        .unwrap();
    net.pump(T0);
    assert_eq!(received(&mut net.b), vec!["привет, Боря"]);
    let ev = events(&mut net.a);
    assert!(ev.contains(&Event::MessageStatus {
        id,
        status: MessageStatus::Sent
    }));
    assert!(ev.contains(&Event::MessageStatus {
        id,
        status: MessageStatus::Delivered
    }));

    for i in 0..3 {
        net.b
            .send_text(&net.a.identity(), &format!("ответ {i}"), T0)
            .unwrap();
        net.a
            .send_text(&net.b.identity(), &format!("ещё {i}"), T0)
            .unwrap();
    }
    net.pump(T0);
    assert_eq!(received(&mut net.a), vec!["ответ 0", "ответ 1", "ответ 2"]);
    assert_eq!(received(&mut net.b), vec!["ещё 0", "ещё 1", "ещё 2"]);

    // Nothing left waiting once everything is confirmed.
    assert!(net.a.store().queued_packets(None, T0).unwrap().is_empty());
    let history = net
        .a
        .store()
        .messages(&net.b.identity(), None, 100)
        .unwrap();
    assert_eq!(history.len(), 7);
    assert!(history
        .iter()
        .filter(|m| m.outgoing)
        .all(|m| m.status == MessageStatus::Delivered));
}

#[test]
fn message_waits_until_contact_is_in_range() {
    let mut net = Net::new();
    net.befriend();
    let id = net.a.send_text(&net.b.identity(), "ты где?", T0).unwrap();
    let m = &net.a.store().messages(&net.b.identity(), None, 1).unwrap()[0];
    assert_eq!((m.id, m.status), (id, MessageStatus::Queued));

    // Hours later, and on another day, they meet.
    let later = T0 + 30 * 3_600_000;
    net.connect(20, later);
    assert_eq!(received(&mut net.b), vec!["ты где?"]);
    let m = &net.a.store().messages(&net.b.identity(), None, 1).unwrap()[0];
    assert_eq!(m.status, MessageStatus::Delivered);
}

#[test]
fn lost_receipt_is_recovered_without_duplicates() {
    let mut net = Net::new();
    net.befriend();
    net.connect(185, T0);
    net.a.send_text(&net.b.identity(), "раз", T0).unwrap();
    // Deliver a -> b, then cut the link before b's receipt gets back.
    while let Some(o) = net.a.poll_output() {
        net.b.link_data(LB, &o.data, T0).unwrap();
    }
    net.disconnect();
    assert_eq!(received(&mut net.b), vec!["раз"]);

    net.connect(185, T0 + 1000);
    assert!(received(&mut net.b).is_empty(), "no duplicate message");
    let m = &net.a.store().messages(&net.b.identity(), None, 1).unwrap()[0];
    assert_eq!(m.status, MessageStatus::Delivered);
}

#[test]
fn retry_on_tick() {
    let mut net = Net::new();
    net.befriend();
    net.connect(185, T0);
    net.a.send_text(&net.b.identity(), "x", T0).unwrap();
    // The packet is lost in the air.
    while net.a.poll_output().is_some() {}
    net.a.tick(T0 + 1000).unwrap();
    assert!(net.a.poll_output().is_none(), "too early to retry");
    net.a.tick(T0 + RETRY_MS + 1).unwrap();
    net.pump(T0 + RETRY_MS + 1);
    assert_eq!(received(&mut net.b), vec!["x"]);
}

#[test]
fn strangers_cannot_message_us() {
    let mut net = Net::new();
    // Only `a` knows `b`; `b` never added `a`.
    let cb = net.b.my_card().unwrap();
    net.a.add_contact(&cb, T0).unwrap();
    net.connect(185, T0);
    let ev = events(&mut net.b);
    assert!(ev.contains(&Event::PeerConnected {
        link: LB,
        peer: net.a.identity(),
        is_contact: false
    }));
    net.a.send_text(&net.b.identity(), "spam", T0).unwrap();
    net.pump(T0);
    assert!(received(&mut net.b).is_empty());
    assert!(net.b.send_text(&net.a.identity(), "hi", T0).is_err());
}

#[test]
fn survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.db");
    let key = StoreKey::from_bytes([9; 32]);
    let mut net = Net::new();
    net.a = Node::open(&path, &key, T0).unwrap();
    net.befriend();
    net.connect(185, T0);
    net.a.send_text(&net.b.identity(), "до", T0).unwrap();
    net.pump(T0);
    net.disconnect();

    let card_before = net.a.my_card().unwrap();
    net.a = Node::open(&path, &key, T0 + 5000).unwrap();
    assert_eq!(net.a.my_card().unwrap(), card_before);
    net.connect(185, T0 + 5000);
    net.b
        .send_text(&net.a.identity(), "после", T0 + 5000)
        .unwrap();
    net.a
        .send_text(&net.b.identity(), "и снова", T0 + 5000)
        .unwrap();
    net.pump(T0 + 5000);
    assert_eq!(received(&mut net.a), vec!["после"]);
    assert_eq!(received(&mut net.b), vec!["до", "и снова"]);
}

#[test]
fn bad_input_does_not_panic() {
    let mut n = node();
    assert!(n.add_contact("VERSE1:abc", T0).is_err());
    let own = n.my_card().unwrap();
    assert!(matches!(n.add_contact(&own, T0), Err(NodeError::OwnCard)));
    n.link_up(5, 100, false).unwrap();
    assert!(n.link_data(5, &[0, 0, 0, 0, 0, 1, 9, 9, 9], T0).is_err());
    assert!(n.link_data(5, &[1, 2, 3], T0).is_err());
    n.link_data(77, &[1, 2, 3], T0).unwrap();
    let stranger = Identity::generate().public();
    assert!(matches!(
        n.send_text(&stranger, "x", T0),
        Err(NodeError::UnknownContact)
    ));
}
