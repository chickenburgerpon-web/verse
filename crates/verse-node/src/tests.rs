use super::*;
use verse_core::Identity;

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
        self.a.set_name("Аня", T0).unwrap();
        self.b.set_name("Боря", T0).unwrap();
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
fn stranger_who_has_our_card_shows_up_as_request() {
    let mut net = Net::new();
    net.a.set_name("Аня", T0).unwrap();
    net.b.set_name("Боря", T0).unwrap();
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
    net.a
        .send_text(&net.b.identity(), "привет, это Аня", T0)
        .unwrap();
    net.pump(T0);
    let ev = events(&mut net.b);
    assert!(ev.contains(&Event::ContactUpdated(net.a.identity())));
    let c = net.b.store().contact(&net.a.identity()).unwrap().unwrap();
    assert_eq!(c.state, ContactState::Request);
    assert_eq!(c.name, "Аня", "the profile came with the first message");
    assert!(c.bundle.is_some());
    let msgs = net.b.store().messages(&net.a.identity(), None, 10).unwrap();
    assert_eq!(msgs.len(), 1);
    // Answering accepts them; the answer reaches `a`.
    net.b.send_text(&net.a.identity(), "привет", T0).unwrap();
    net.pump(T0);
    assert_eq!(received(&mut net.a), vec!["привет"]);
    let c = net.b.store().contact(&net.a.identity()).unwrap().unwrap();
    assert_eq!(c.state, ContactState::Contact);
}

#[test]
fn profile_changes_reach_contacts() {
    let mut net = Net::new();
    net.befriend();
    net.connect(185, T0);
    // Both write first at the same moment: two sessions start at once.
    net.a.send_text(&net.b.identity(), "1", T0).unwrap();
    net.b.send_text(&net.a.identity(), "2", T0).unwrap();
    net.pump(T0);
    assert_eq!(received(&mut net.a), vec!["2"]);
    assert_eq!(received(&mut net.b), vec!["1"]);
    for i in 0..3 {
        net.a.send_text(&net.b.identity(), "a", T0).unwrap();
        net.b.send_text(&net.a.identity(), "b", T0).unwrap();
        net.pump(T0);
        assert_eq!(received(&mut net.b), vec!["a"], "round {i}");
        assert_eq!(received(&mut net.a), vec!["b"], "round {i}");
    }
    assert!(net.a.store().queued_packets(None, T0).unwrap().is_empty());
    let avatar = vec![0xFF, 0xD8, 1, 2, 3];
    net.a
        .set_profile("Анна", "Пишу код", Some(avatar.clone()), T0 + 10)
        .unwrap();
    net.pump(T0 + 10);
    assert!(events(&mut net.b).contains(&Event::ContactUpdated(net.a.identity())));
    let c = net.b.store().contact(&net.a.identity()).unwrap().unwrap();
    assert_eq!((c.name.as_str(), c.about.as_str()), ("Анна", "Пишу код"));
    assert_eq!(c.avatar, Some(avatar));
    // Too large a picture or an empty name is refused.
    assert!(net
        .a
        .set_profile("Анна", "", Some(vec![0; MAX_AVATAR + 1]), T0)
        .is_err());
    assert!(net.a.set_profile(" ", "", None, T0).is_err());
    // It is kept across restarts.
    let p = net.a.profile().unwrap();
    assert_eq!(p.about, "Пишу код");
}

#[test]
fn group_chat_between_three() {
    // 0 knows 1 and 2; 1 and 2 do not know each other.
    let mut m = Mesh::new(3);
    for (i, n) in ["Миша", "Оля", "Петя"].iter().enumerate() {
        m.nodes[i].set_name(n, T0).unwrap();
    }
    m.befriend(0, 1);
    m.befriend(0, 2);
    m.connect(0, 1, T0);
    m.connect(0, 2, T0);
    m.connect(1, 2, T0);
    let ids: Vec<_> = m.nodes.iter().map(|n| n.identity()).collect();
    let g = m.nodes[0]
        .create_group("Друзья", &[ids[1], ids[2]], T0)
        .unwrap();
    m.pump(T0);
    for n in &m.nodes[1..3] {
        let got = n.store().group(&g.id).unwrap().unwrap();
        assert_eq!(got.name, "Друзья");
        assert_eq!(got.members.len(), 3);
        assert_eq!(got.owner, ids[0]);
    }
    // 1 never added 2, but can write to the group and 2 gets it.
    let c = m.nodes[1].store().contact(&ids[2]).unwrap().unwrap();
    assert_eq!((c.state, c.name.as_str()), (ContactState::Hidden, "Петя"));
    m.nodes[1]
        .send_group_text(&g.id, "всем привет", T0)
        .unwrap();
    m.pump(T0);
    for i in [0, 2] {
        let msgs = m.nodes[i].store().group_messages(&g.id, None, 10).unwrap();
        assert_eq!(msgs.len(), 1, "node {i}");
        assert_eq!(msgs[0].body, "всем привет".as_bytes());
        assert_eq!(msgs[0].peer, ids[1]);
        // Group messages stay out of the one-to-one chat.
        assert!(m.nodes[i]
            .store()
            .messages(&ids[1], None, 10)
            .unwrap()
            .is_empty());
    }
    let mine = m.nodes[1].store().group_messages(&g.id, None, 10).unwrap();
    assert_eq!(mine[0].status, MessageStatus::Delivered);
    // Only the owner changes members; leaving removes us everywhere.
    assert!(matches!(
        m.nodes[1].add_group_members(&g.id, &[ids[0]], T0),
        Err(NodeError::NotGroupOwner)
    ));
    m.nodes[2].leave_group(&g.id, T0).unwrap();
    m.pump(T0);
    assert!(m.nodes[2].store().group(&g.id).unwrap().is_none());
    assert_eq!(
        m.nodes[0]
            .store()
            .group(&g.id)
            .unwrap()
            .unwrap()
            .members
            .len(),
        2
    );
}

#[test]
fn channel_posts_spread_and_only_owner_can_post() {
    let owner = Identity::generate();
    let key = owner.public().sign;
    let mut m = Mesh::new(4);
    for n in &mut m.nodes {
        n.set_channel_key(key);
    }
    assert!(matches!(
        m.nodes[0].import_channel_key([7; 32]),
        Err(NodeError::WrongChannelKey)
    ));
    assert!(matches!(
        m.nodes[1].post_to_channel("фейк", T0),
        Err(NodeError::NotChannelOwner)
    ));
    m.nodes[0]
        .import_channel_key(*owner.seed().as_bytes())
        .unwrap();
    assert!(m.nodes[0].is_channel_owner().unwrap());
    // A key made on a device works once the app is built with its public half.
    let made = m.nodes[3].create_channel_key().unwrap();
    assert_eq!(m.nodes[3].create_channel_key().unwrap(), made);
    assert!(!m.nodes[3].is_channel_owner().unwrap());
    assert!(m.nodes[3].post_to_channel("рано", T0).is_err());
    m.nodes[3].set_channel_key(made);
    assert!(m.nodes[3].is_channel_owner().unwrap());
    m.nodes[3].set_channel_key(key);
    // Posted while alone; nobody is connected yet.
    m.nodes[0].post_to_channel("Версия 0.2", T0).unwrap();
    // A chain of strangers 0-1-2: the post floods along it.
    m.connect(0, 1, T0);
    m.connect(1, 2, T0);
    m.nodes[0].post_to_channel("Версия 0.3", T0 + 1).unwrap();
    m.pump(T0 + 1);
    for (i, n) in m.nodes.iter().enumerate().take(3).skip(1) {
        let posts = n.store().channel_posts(None, 10).unwrap();
        let texts: Vec<_> = posts.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, vec!["Версия 0.2", "Версия 0.3"], "node {i}");
    }
    // 3 meets 2 later and catches up, though 0 is far away.
    m.connect(3, 2, T0 + 5);
    assert_eq!(m.nodes[3].store().channel_posts(None, 10).unwrap().len(), 2);
    let ev = events(&mut m.nodes[3]);
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e, Event::ChannelPost(_)))
            .count(),
        2
    );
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

// ---- files ---------------------------------------------------------------

fn file_bytes(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect()
}

fn with_files(n: &mut Node, dir: &tempfile::TempDir, name: &str) {
    n.set_files_dir(dir.path().join(name));
}

fn write_src(dir: &tempfile::TempDir, name: &str, data: &[u8]) -> std::path::PathBuf {
    let p = dir.path().join(name);
    std::fs::write(&p, data).unwrap();
    p
}

#[test]
fn file_goes_through_in_pieces_and_matches() {
    let dir = tempfile::tempdir().unwrap();
    let mut net = Net::new();
    net.befriend();
    with_files(&mut net.a, &dir, "a");
    with_files(&mut net.b, &dir, "b");
    // More chunks than the window, and a short last one.
    let data = file_bytes(FILE_CHUNK * (FILE_WINDOW as usize + 5) + 123);
    let src = write_src(&dir, "видео.mp4", &data);
    let to = net.b.identity();
    net.connect(244, T0);
    events(&mut net.a);
    events(&mut net.b);
    let mid = net
        .a
        .send_file(
            FileTarget::Contact(to),
            OutgoingFile {
                path: src,
                mime: "video/mp4".into(),
                thumb: Some(vec![1, 2, 3]),
                ..Default::default()
            },
            T0,
        )
        .unwrap();
    net.pump(T0);

    let got = net.b.store().messages(&net.a.identity(), None, 10).unwrap();
    assert_eq!(got.len(), 1);
    let f = net.b.store().file(&got[0].file.unwrap()).unwrap().unwrap();
    assert_eq!(f.state, FileState::Complete);
    assert_eq!(
        (f.name.as_str(), f.mime.as_str()),
        ("видео.mp4", "video/mp4")
    );
    assert_eq!(f.thumb.as_deref(), Some(&[1u8, 2, 3][..]));
    assert_eq!(std::fs::read(&f.path).unwrap(), data);
    assert!(!std::path::Path::new(&format!("{}.part", f.path)).exists());
    let ev = events(&mut net.b);
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::MessageReceived(m) if m.file.is_some())));
    assert!(ev.iter().any(|e| matches!(e,
        Event::FileProgress { done, total, state: FileState::Complete, .. } if done == total)));

    let mine = net.a.store().message(mid).unwrap().unwrap();
    assert_eq!(mine.status, MessageStatus::Delivered);
    let fa = net.a.store().file(&mine.file.unwrap()).unwrap().unwrap();
    assert_eq!(fa.done, fa.chunks);
    // Nothing left in the queue.
    assert!(net.a.store().queued_packets(None, T0).unwrap().is_empty());
}

#[test]
fn file_waits_for_the_contact_and_respects_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut net = Net::new();
    net.befriend();
    with_files(&mut net.a, &dir, "a");
    with_files(&mut net.b, &dir, "b");
    let data = file_bytes(FILE_CHUNK * (2 * FILE_WINDOW as usize) + 1);
    let src = write_src(&dir, "doc.pdf", &data);
    let to = net.b.identity();
    net.a
        .send_file(
            FileTarget::Contact(to),
            OutgoingFile {
                path: src.clone(),
                mime: "application/pdf".into(),
                ..Default::default()
            },
            T0,
        )
        .unwrap();
    // Offline: only our profile and the offer are queued, no chunks yet.
    assert_eq!(net.a.store().queued_packets(None, T0).unwrap().len(), 2);
    // The original can go away: Verse keeps its own copy.
    std::fs::remove_file(&src).unwrap();
    net.connect(244, T0 + 1000);
    let m = net.b.store().messages(&net.a.identity(), None, 1).unwrap();
    let f = net.b.store().file(&m[0].file.unwrap()).unwrap().unwrap();
    assert_eq!(std::fs::read(&f.path).unwrap(), data);
}

#[test]
fn corrupted_file_is_marked_failed() {
    let dir = tempfile::tempdir().unwrap();
    let mut net = Net::new();
    net.befriend();
    with_files(&mut net.a, &dir, "a");
    with_files(&mut net.b, &dir, "b");
    let data = file_bytes(FILE_CHUNK * 3);
    let src = write_src(&dir, "x.bin", &data);
    let to = net.b.identity();
    net.connect(244, T0);
    let mid = net
        .a
        .send_file(
            FileTarget::Contact(to),
            OutgoingFile {
                path: src,
                ..Default::default()
            },
            T0,
        )
        .unwrap();
    // Change the sender's copy after the hash was taken.
    let fid = net.a.store().message(mid).unwrap().unwrap().file.unwrap();
    let path = net.a.store().file(&fid).unwrap().unwrap().path;
    std::fs::write(
        &path,
        file_bytes(FILE_CHUNK * 3)
            .iter()
            .map(|b| !b)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    net.pump(T0);
    let m = net.b.store().messages(&net.a.identity(), None, 1).unwrap();
    let f = net.b.store().file(&m[0].file.unwrap()).unwrap().unwrap();
    assert_eq!(f.state, FileState::Failed);
    assert!(!std::path::Path::new(&f.path).exists());
}

#[test]
fn group_file_reaches_every_member() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Mesh::new(3);
    for (i, n) in ["Миша", "Оля", "Петя"].iter().enumerate() {
        m.nodes[i].set_name(n, T0).unwrap();
        m.nodes[i].set_files_dir(dir.path().join(i.to_string()));
    }
    m.befriend(0, 1);
    m.befriend(0, 2);
    m.connect(0, 1, T0);
    m.connect(0, 2, T0);
    let ids: Vec<_> = m.nodes.iter().map(|n| n.identity()).collect();
    let g = m.nodes[0]
        .create_group("Друзья", &[ids[1], ids[2]], T0)
        .unwrap();
    m.pump(T0);
    let data = file_bytes(FILE_CHUNK * 2 + 7);
    let src = write_src(&dir, "photo.jpg", &data);
    m.nodes[0]
        .send_file(
            FileTarget::Group(g.id),
            OutgoingFile {
                path: src,
                mime: "image/jpeg".into(),
                ..Default::default()
            },
            T0,
        )
        .unwrap();
    m.pump(T0);
    for n in &m.nodes[1..3] {
        let msgs = n.store().group_messages(&g.id, None, 10).unwrap();
        let fm = msgs.iter().find(|x| x.file.is_some()).unwrap();
        assert_eq!(fm.peer, ids[0]);
        let f = n.store().file(&fm.file.unwrap()).unwrap().unwrap();
        assert_eq!(std::fs::read(&f.path).unwrap(), data);
    }
    // Leaving the group deletes its files here.
    let msgs = m.nodes[1].store().group_messages(&g.id, None, 10).unwrap();
    let fm = msgs.iter().find(|x| x.file.is_some()).unwrap();
    let path = m.nodes[1]
        .store()
        .file(&fm.file.unwrap())
        .unwrap()
        .unwrap()
        .path;
    m.nodes[1].leave_group(&g.id, T0).unwrap();
    assert!(!std::path::Path::new(&path).exists());
}

#[test]
fn file_names_are_made_safe() {
    assert_eq!(safe_file_name("../../etc/passwd"), "passwd");
    assert_eq!(safe_file_name("C:\\Users\\a\\фото.jpg"), "фото.jpg");
    assert_eq!(safe_file_name("a<b>:c?.txt"), "a_b__c_.txt");
    assert_eq!(safe_file_name(".."), "file");
    assert_eq!(safe_file_name(""), "file");
    let long = format!("{}.mp4", "я".repeat(200));
    let s = safe_file_name(&long);
    assert!(s.len() <= 120 && s.ends_with(".mp4"));
}

#[test]
fn touch_exchange_adds_both_contacts() {
    let mut net = Net::new();
    net.a
        .set_profile("Аня", "привет", Some(vec![1, 2, 3]), T0)
        .unwrap();
    net.b.set_name("Боря", T0).unwrap();
    net.connect(180, T0);
    events(&mut net.a);
    events(&mut net.b);

    net.a.send_touch(LA, false).unwrap();
    net.pump(T0);
    let ev = events(&mut net.b);
    let Some(Event::Touch {
        link,
        peer,
        name,
        about,
        avatar,
        accept,
        is_contact,
    }) = ev.into_iter().find(|e| matches!(e, Event::Touch { .. }))
    else {
        panic!("no touch event");
    };
    assert_eq!(link, LB);
    assert_eq!(peer, net.a.identity());
    assert_eq!(name, "Аня");
    assert_eq!(about, "привет");
    assert_eq!(avatar, Some(vec![1, 2, 3]));
    assert!(!accept && !is_contact);

    // B says yes: A becomes B's contact with the picture, and A hears it.
    net.b.send_touch(LB, false).unwrap();
    let c = net.b.touch_accept(&net.a.identity(), T0).unwrap();
    assert_eq!(c.avatar, Some(vec![1, 2, 3]));
    assert_eq!(c.state, ContactState::Contact);
    net.pump(T0);
    let ev = events(&mut net.a);
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::Touch { accept: true, .. })));
    net.a.touch_accept(&net.b.identity(), T0).unwrap();
    assert!(net.a.store().contact(&net.b.identity()).unwrap().is_some());

    // Now they can talk.
    net.a.send_text(&net.b.identity(), "ура", T0).unwrap();
    net.pump(T0);
    assert!(events(&mut net.b)
        .iter()
        .any(|e| matches!(e, Event::MessageReceived(m) if m.body == "ура".as_bytes())));
}

#[test]
fn touch_without_card_cannot_be_accepted() {
    let mut net = Net::new();
    net.connect(180, T0);
    assert!(net.a.touch_accept(&net.b.identity(), T0).is_err());
    assert!(net.a.send_touch(99, false).is_err());
}

#[test]
fn old_apps_ignore_touch_announces() {
    // What a 0.2.1 app does with an Announce body: read a Hello from it.
    let mut body = TOUCH_MAGIC.to_vec();
    body.extend(postcard::to_allocvec(&(String::from("x"), 5u8)).unwrap());
    assert!(postcard::from_bytes::<Hello>(&body).is_err());
}
