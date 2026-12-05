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

/// Several nodes and the links between them, by (node, link id) pairs.
struct Mesh {
    nodes: Vec<Node>,
    /// (node a, link at a, node b, link at b)
    links: Vec<(usize, LinkId, usize, LinkId)>,
    next: LinkId,
}

impl Mesh {
    fn new(n: usize) -> Self {
        Mesh {
            nodes: (0..n).map(|_| node()).collect(),
            links: Vec::new(),
            next: 100,
        }
    }

    fn befriend(&mut self, a: usize, b: usize) {
        let ca = self.nodes[a].my_card().unwrap();
        let cb = self.nodes[b].my_card().unwrap();
        self.nodes[a].add_contact(&cb, T0).unwrap();
        self.nodes[b].add_contact(&ca, T0).unwrap();
    }

    fn connect(&mut self, a: usize, b: usize, now: i64) {
        let (la, lb) = (self.next, self.next + 1);
        self.next += 2;
        self.links.push((a, la, b, lb));
        self.nodes[b].link_up(lb, 512, false).unwrap();
        self.nodes[a].link_up(la, 512, true).unwrap();
        self.pump(now);
    }

    fn disconnect(&mut self, a: usize, b: usize) {
        let mut keep = Vec::new();
        for l in self.links.drain(..) {
            if (l.0, l.2) == (a, b) || (l.0, l.2) == (b, a) {
                self.nodes[l.0].link_down(l.1);
                self.nodes[l.2].link_down(l.3);
            } else {
                keep.push(l);
            }
        }
        self.links = keep;
    }

    fn pump(&mut self, now: i64) {
        loop {
            let mut moved = false;
            for i in 0..self.nodes.len() {
                while let Some(o) = self.nodes[i].poll_output() {
                    moved = true;
                    let route = self.links.iter().find_map(|&(a, la, b, lb)| {
                        if a == i && la == o.link {
                            Some((b, lb))
                        } else if b == i && lb == o.link {
                            Some((a, la))
                        } else {
                            None
                        }
                    });
                    if let Some((to, link)) = route {
                        self.nodes[to].link_data(link, &o.data, now).unwrap();
                    }
                }
            }
            if !moved {
                break;
            }
        }
    }

    fn status_of_last(&self, n: usize, peer: usize) -> MessageStatus {
        let p = self.nodes[peer].identity();
        let msgs = self.nodes[n].store().messages(&p, None, 10).unwrap();
        msgs.iter().rev().find(|m| m.outgoing).unwrap().status
    }
}

#[test]
fn message_hops_through_a_stranger() {
    // 0 — 1 — 2: 0 and 2 are friends, 1 is a stranger in the middle.
    let mut m = Mesh::new(3);
    m.befriend(0, 2);
    m.connect(0, 1, T0);
    m.connect(1, 2, T0);
    let to = m.nodes[2].identity();
    m.nodes[0].send_text(&to, "через соседа", T0).unwrap();
    m.pump(T0);
    assert_eq!(received(&mut m.nodes[2]), vec!["через соседа"]);
    assert!(received(&mut m.nodes[1]).is_empty());
    assert_eq!(m.status_of_last(0, 2), MessageStatus::Delivered);
}

#[test]
fn message_is_carried_while_offline() {
    // 0 meets 1, then 1 walks over to 2 (who 0 never meets).
    let mut m = Mesh::new(3);
    m.befriend(0, 2);
    let to = m.nodes[2].identity();
    m.nodes[0].send_text(&to, "передай", T0).unwrap();
    m.connect(0, 1, T0);
    assert_eq!(m.status_of_last(0, 2), MessageStatus::Sent);
    m.disconnect(0, 1);
    m.connect(1, 2, T0 + 1000);
    assert_eq!(received(&mut m.nodes[2]), vec!["передай"]);
    // The receipt rides back the same way.
    m.disconnect(1, 2);
    m.connect(1, 0, T0 + 2000);
    assert_eq!(m.status_of_last(0, 2), MessageStatus::Delivered);
}

#[test]
fn mesh_loop_delivers_once() {
    // A ring 0-1-2-3-0: copies arrive by two paths but show once.
    let mut m = Mesh::new(4);
    m.befriend(0, 2);
    m.connect(0, 1, T0);
    m.connect(1, 2, T0);
    m.connect(2, 3, T0);
    m.connect(3, 0, T0);
    let to = m.nodes[2].identity();
    m.nodes[0].send_text(&to, "один раз", T0).unwrap();
    m.pump(T0);
    assert_eq!(received(&mut m.nodes[2]), vec!["один раз"]);
}

fn signals(n: &mut Node) -> Vec<(PublicIdentity, String)> {
    events(n)
        .into_iter()
        .filter_map(|e| match e {
            Event::Signal { peer, data } => Some((peer, data)),
            _ => None,
        })
        .collect()
}

#[test]
fn call_signals_go_both_ways_and_are_not_stored() {
    let mut net = Net::new();
    net.befriend();
    net.connect(185, T0);
    events(&mut net.a);
    events(&mut net.b);
    let (ia, ib) = (net.a.identity(), net.b.identity());

    assert!(net.a.send_signal(&ib, r#"{"t":"offer"}"#, T0).unwrap());
    net.pump(T0);
    assert_eq!(
        signals(&mut net.b),
        vec![(ia, r#"{"t":"offer"}"#.to_string())]
    );
    assert!(net.b.send_signal(&ia, r#"{"t":"answer"}"#, T0).unwrap());
    net.pump(T0);
    assert_eq!(
        signals(&mut net.a),
        vec![(ib, r#"{"t":"answer"}"#.to_string())]
    );

    // Nothing in the chat history and nothing queued for retry.
    assert!(net.a.store().messages(&ib, None, 10).unwrap().is_empty());
    assert!(net.b.store().messages(&ia, None, 10).unwrap().is_empty());
    net.a.tick(T0 + RETRY_MS * 2).unwrap();
    net.pump(T0 + RETRY_MS * 2);
    assert!(signals(&mut net.b).is_empty());
}

#[test]
fn call_signal_to_unreachable_contact_reports_false() {
    let mut net = Net::new();
    net.befriend();
    let ib = net.b.identity();
    assert!(!net.a.send_signal(&ib, "x", T0).unwrap());
    let big = "x".repeat(MAX_SIGNAL + 1);
    assert!(matches!(
        net.a.send_signal(&ib, &big, T0),
        Err(NodeError::TooLong)
    ));
}

#[test]
fn call_signal_hops_through_a_stranger() {
    let mut m = Mesh::new(3);
    m.befriend(0, 2);
    m.connect(0, 1, T0);
    m.connect(1, 2, T0);
    let to = m.nodes[2].identity();
    assert!(m.nodes[0].send_signal(&to, "ice", T0).unwrap());
    m.pump(T0);
    assert_eq!(signals(&mut m.nodes[2]).len(), 1);
    assert!(signals(&mut m.nodes[1]).is_empty());
}
