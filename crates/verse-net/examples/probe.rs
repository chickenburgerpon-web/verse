//! Join the public DHT and print what happens: `cargo run --example probe`.
use std::time::{Duration, Instant};
use verse_net::{Config, Net, NetEvent};

fn main() {
    let net = Net::start(Config::default()).expect("start");
    let end = Instant::now() + Duration::from_secs(60);
    while Instant::now() < end {
        if let Some(NetEvent::Status(s)) = net.recv_timeout(Duration::from_secs(1)) {
            println!("{s:?}");
        }
    }
}
