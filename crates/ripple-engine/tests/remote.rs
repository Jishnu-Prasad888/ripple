//! The SCPI server on a real engine fed by the simulator, over TCP.
#![allow(clippy::unwrap_used)]

use ripple_engine::Settings;
use ripple_engine::remote::{HeadlessHost, Server};
use ripple_sim::{Signal, Simulator};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

struct Client {
    out: TcpStream,
    input: BufReader<TcpStream>,
}

impl Client {
    fn connect(addr: std::net::SocketAddr) -> Client {
        let out = TcpStream::connect(addr).unwrap();
        out.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let input = BufReader::new(out.try_clone().unwrap());
        Client { out, input }
    }
    fn send(&mut self, line: &str) {
        self.out.write_all(format!("{line}\n").as_bytes()).unwrap();
    }
    fn ask(&mut self, line: &str) -> String {
        self.send(line);
        let mut s = String::new();
        self.input.read_line(&mut s).unwrap();
        s.trim_end().to_string()
    }
    fn block(&mut self, line: &str) -> Vec<u8> {
        self.send(line);
        let mut head = [0u8; 2];
        self.input.read_exact(&mut head).unwrap();
        assert_eq!(head[0], b'#');
        let digits = usize::from(head[1] - b'0');
        let mut len = vec![0u8; digits];
        self.input.read_exact(&mut len).unwrap();
        let len: usize = String::from_utf8(len).unwrap().parse().unwrap();
        let mut data = vec![0u8; len + 1];
        self.input.read_exact(&mut data).unwrap();
        assert_eq!(data.pop(), Some(b'\n'));
        data
    }
}

#[test]
fn scpi_over_tcp_against_the_simulator() {
    let mut sim = Simulator::new();
    sim.set_signal(0, Signal::sine(1000.0, 1.0));
    sim.set_signal(1, Signal::square(2000.0, 1.0, 0.25));
    let mut s = Settings::default();
    s.timebase.sec_per_div = 1e-3;
    let host = HeadlessHost::start(Box::new(sim), s).unwrap();
    let server = Server::start(host, 0).unwrap();
    let mut c = Client::connect(server.addr());

    assert!(c.ask("*IDN?").starts_with("Ripple,"));
    // Wait for a record (the count is 0 until the first one; the point
    // count is the expected length even before that).
    let t = Instant::now();
    while c.ask(":ACQ:COUN?") == "0" {
        assert!(t.elapsed() < Duration::from_secs(10), "no record");
        std::thread::sleep(Duration::from_millis(50));
    }
    let reply = c.ask(":MEAS? FREQ,CHAN1");
    let f: f64 = reply.parse().unwrap_or_else(|_| panic!("{reply}"));
    assert!((f - 1000.0).abs() < 5.0, "{f}");
    let duty: f64 = c.ask(":MEAS? DUTY,CHAN2").parse().unwrap();
    assert!((duty - 25.0).abs() < 2.0, "{duty}");

    let pre: serde_json::Value = serde_json::from_str(&c.ask(":WAV:PRE?")).unwrap();
    let points = pre["points"].as_u64().unwrap() as usize;
    let data = c.block(":WAV:DATA? CHAN1");
    assert_eq!(data.len(), points * 4);
    let volts: Vec<f32> = data
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    let max = volts.iter().copied().fold(f32::MIN, f32::max);
    assert!((max - 1.0).abs() < 0.15, "{max}");

    c.send(":CHAN1:SCAL 0.5");
    assert_eq!(c.ask(":CHAN1:SCAL?"), "5.000000E-1");
    c.send(":STOP");
    let t = Instant::now();
    while c.ask(":TRIG:STAT?") != "STOPPED" {
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(c.ask("SYST:ERR?"), "0,\"No error\"");
    // A second client works alongside.
    let mut d = Client::connect(server.addr());
    assert_eq!(d.ask("*OPC?"), "1");
    drop(server);
}
