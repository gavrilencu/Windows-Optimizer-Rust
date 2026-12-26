//! Latency benchmark (ICMP with TCP fallback) and DNS resolver benchmark. Both are read-only.

use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::NetworkManagement::IpHelper::{ICMP_ECHO_REPLY, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho};

use crate::network::{self, DNS};
use crate::sysinfo::{self, Env};
use crate::tweaks::Step;
use crate::worker::QuickItem;
use crate::{backup, reg};

const TIMEOUT: Duration = Duration::from_millis(1000);

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Target {
    pub label: String,
    pub host: String,
}

pub fn default_targets() -> Vec<Target> {
    [
        ("Cloudflare", "1.1.1.1"),
        ("Google", "8.8.8.8"),
        ("Frankfurt", "fra-de-ping.vultr.com"),
        ("Amsterdam", "ams-nl-ping.vultr.com"),
        ("New Jersey", "nj-us-ping.vultr.com"),
    ]
    .map(|(l, h)| Target { label: l.into(), host: h.into() })
    .into()
}

pub fn valid_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && h.starts_with(|c: char| c.is_ascii_alphanumeric())
        && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Stat {
    pub label: String,
    pub host: String,
    pub address: String,
    /// "ICMP", or "TCP" when the server ignores pings.
    pub method: String,
    pub sent: u32,
    pub received: u32,
    pub min: f32,
    pub avg: f32,
    pub max: f32,
    pub jitter: f32,
    pub error: Option<String>,
}

impl Stat {
    pub fn loss(&self) -> f32 {
        if self.sent == 0 { 100.0 } else { 100.0 * (self.sent - self.received) as f32 / self.sent as f32 }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct BenchRun {
    pub time: String,
    pub samples: u32,
    pub stats: Vec<Stat>,
}

/// Average change between consecutive replies. A lost packet breaks the pair.
fn jitter(times: &[Option<f32>]) -> f32 {
    let d: Vec<f32> = times.windows(2).filter_map(|w| Some((w[1]? - w[0]?).abs())).collect();
    d.iter().sum::<f32>() / d.len().max(1) as f32
}

fn stat(t: &Target, address: &str, method: &str, times: &[Option<f32>]) -> Stat {
    let ok: Vec<f32> = times.iter().flatten().copied().collect();
    let n = ok.len().max(1) as f32;
    Stat {
        label: t.label.clone(),
        host: t.host.clone(),
        address: address.into(),
        method: method.into(),
        sent: times.len() as u32,
        received: ok.len() as u32,
        min: ok.iter().copied().reduce(f32::min).unwrap_or(0.0),
        avg: ok.iter().sum::<f32>() / n,
        max: ok.iter().copied().reduce(f32::max).unwrap_or(0.0),
        jitter: jitter(times),
        error: None,
    }
}

/// Name lookup has no timeout of its own, so it runs on a thread we can stop waiting for.
fn resolve(host: &str) -> Result<Ipv4Addr, String> {
    if let Ok(a) = host.parse() {
        return Ok(a);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let name = host.to_owned();
    std::thread::spawn(move || {
        let r = (name.as_str(), 0).to_socket_addrs().map(|mut a| {
            a.find_map(|s| if let IpAddr::V4(v) = s.ip() { Some(v) } else { None })
        });
        let _ = tx.send(r);
    });
    match rx.recv_timeout(Duration::from_secs(4)) {
        Ok(Ok(Some(a))) => Ok(a),
        Ok(Ok(None)) => Err("no IPv4 address".into()),
        _ => Err("name not found".into()),
    }
}

struct Icmp(windows_sys::Win32::Foundation::HANDLE);
impl Icmp {
    fn open() -> Option<Self> {
        let h = unsafe { IcmpCreateFile() };
        (h != INVALID_HANDLE_VALUE).then_some(Self(h))
    }
    /// Timed with the high-resolution clock; the API itself reports whole milliseconds only.
    fn ping(&self, addr: Ipv4Addr) -> Option<f32> {
        let data = [0x57u8; 32];
        let mut buf = [0u64; 32];
        let t = Instant::now();
        let n = unsafe {
            IcmpSendEcho(
                self.0,
                u32::from_ne_bytes(addr.octets()),
                data.as_ptr().cast(),
                data.len() as u16,
                std::ptr::null(),
                buf.as_mut_ptr().cast(),
                size_of_val(&buf) as u32,
                TIMEOUT.as_millis() as u32,
            )
        };
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        let reply = unsafe { &*buf.as_ptr().cast::<ICMP_ECHO_REPLY>() };
        (n > 0 && reply.Status == 0).then_some(ms)
    }
}
impl Drop for Icmp {
    fn drop(&mut self) {
        unsafe { IcmpCloseHandle(self.0) };
    }
}

fn tcp_ping(addr: Ipv4Addr) -> Option<f32> {
    let t = Instant::now();
    match TcpStream::connect_timeout(&SocketAddr::from((addr, 443)), TIMEOUT) {
        Ok(_) => {}
        // A refusal is still an answer from the server.
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => {}
        Err(_) => return None,
    }
    Some(t.elapsed().as_secs_f32() * 1000.0)
}

fn measure(t: &Target, samples: u32, cancel: &AtomicBool, done: &AtomicUsize) -> Stat {
    let failed = |e: String| Stat { error: Some(e), ..stat(t, "", "", &[]) };
    if !valid_host(&t.host) {
        return failed("not a valid address".into());
    }
    let addr = match resolve(&t.host) {
        Ok(a) => a,
        Err(e) => return failed(e),
    };
    let Some(icmp) = Icmp::open() else { return failed("ping is not available".into()) };
    let run = |probe: &dyn Fn() -> Option<f32>, give_up: usize| {
        let mut v: Vec<Option<f32>> = Vec::new();
        for i in 0..samples {
            if cancel.load(Ordering::Relaxed) || (v.len() == give_up && v.iter().all(Option::is_none)) {
                break;
            }
            if i > 0 {
                std::thread::sleep(Duration::from_millis(200));
            }
            v.push(probe());
            done.fetch_add(1, Ordering::Relaxed);
        }
        v
    };
    let times = run(&|| icmp.ping(addr), 4);
    // Many game servers ignore pings; the time to open a connection is a fair substitute.
    if times.iter().all(Option::is_none) && !cancel.load(Ordering::Relaxed) {
        let tcp = run(&|| tcp_ping(addr), 4);
        if tcp.iter().any(Option::is_some) {
            return stat(t, &addr.to_string(), "TCP", &tcp);
        }
        return Stat { error: Some("no reply".into()), ..stat(t, &addr.to_string(), "", &times) };
    }
    stat(t, &addr.to_string(), "ICMP", &times)
}

/// Test all targets side by side.
pub fn bench(targets: &[Target], samples: u32, cancel: &AtomicBool, on_progress: &dyn Fn(f32)) -> Result<BenchRun, String> {
    let done = AtomicUsize::new(0);
    let total = (targets.len() * samples as usize).max(1);
    let stats = std::thread::scope(|sc| {
        let jobs: Vec<_> = targets.iter().map(|t| sc.spawn(|| measure(t, samples, cancel, &done))).collect();
        while !jobs.iter().all(|j| j.is_finished()) {
            on_progress((done.load(Ordering::Relaxed) as f32 / total as f32).min(1.0));
            std::thread::sleep(Duration::from_millis(100));
        }
        jobs.into_iter().filter_map(|j| j.join().ok()).collect()
    });
    if cancel.load(Ordering::Relaxed) {
        return Err("Benchmark cancelled".into());
    }
    Ok(BenchRun { time: sysinfo::timestamp(), samples, stats })
}

// ------------------------------------------------------------------- baseline

#[derive(Default, Serialize, Deserialize)]
pub struct Saved {
    pub targets: Vec<Target>,
    pub baseline: Option<BenchRun>,
}

/// Kept on disk because many network tweaks need a restart before "after" can be measured.
/// Elevated runs use the admin-only folder, so no one can redirect the write.
fn saved_path(elevated: bool) -> Option<PathBuf> {
    let dir = if elevated {
        backup::data_dir()
    } else {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("WinForge")
    };
    Some(dir.join("net-bench.json"))
}

pub fn load(env: &Env) -> Saved {
    let read = |elevated| serde_json::from_slice::<Saved>(&std::fs::read(saved_path(elevated)?).ok()?).ok();
    let mut s = read(env.elevated).or_else(|| read(!env.elevated)).unwrap_or_default();
    s.targets.retain(|t| valid_host(&t.host));
    if s.targets.is_empty() {
        s.targets = default_targets();
    }
    s
}

pub fn save(env: &Env, s: &Saved) -> Result<(), String> {
    let path = saved_path(env.elevated).ok_or("no profile folder")?;
    let write = || -> io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&path, serde_json::to_vec_pretty(s)?)
    };
    write().map_err(|e| format!("cannot save {}: {e}", path.display()))
}

// ------------------------------------------------------------------------ DNS

#[derive(Clone, Debug, Serialize)]
pub struct DnsResult {
    pub name: String,
    pub server: String,
    /// Median answer time in milliseconds.
    pub median: f32,
    pub worst: f32,
    pub sent: u32,
    pub answered: u32,
    /// Index into `network::DNS`, for the built-in resolvers.
    #[serde(skip)]
    pub preset: Option<usize>,
    #[serde(skip)]
    pub current: bool,
}

const DOMAINS: &[&str] = &[
    "www.microsoft.com", "www.google.com", "store.steampowered.com", "github.com", "www.youtube.com",
    "discord.com", "www.wikipedia.org", "www.epicgames.com",
];

fn query(id: u16, domain: &str) -> Vec<u8> {
    let mut q = Vec::with_capacity(64);
    q.extend(id.to_be_bytes());
    q.extend([1, 0, 0, 1, 0, 0, 0, 0, 0, 0]); // recursion desired, one question
    for part in domain.split('.') {
        q.push(part.len() as u8);
        q.extend(part.as_bytes());
    }
    q.extend([0, 0, 1, 0, 1]); // A record, internet class
    q
}

/// A successful answer to our query, not an error or someone else's packet.
fn is_answer(id: u16, r: &[u8]) -> bool {
    r.len() >= 12 && r[..2] == id.to_be_bytes() && r[2] & 0x80 != 0 && r[3] & 0x0f == 0
}

fn ask(sock: &UdpSocket, id: u16, domain: &str) -> Option<f32> {
    let t = Instant::now();
    sock.send(&query(id, domain)).ok()?;
    let mut buf = [0u8; 1500];
    while let Some(left) = TIMEOUT.checked_sub(t.elapsed()).filter(|d| !d.is_zero()) {
        sock.set_read_timeout(Some(left)).ok()?;
        let n = sock.recv(&mut buf).ok()?;
        if buf[..n].starts_with(&id.to_be_bytes()) {
            return is_answer(id, &buf[..n]).then(|| t.elapsed().as_secs_f32() * 1000.0);
        }
    }
    None
}

fn time_resolver(server: IpAddr, cancel: &AtomicBool) -> (Vec<f32>, u32) {
    let local: SocketAddr = if server.is_ipv4() { ([0, 0, 0, 0], 0).into() } else { ([0u16; 8], 0).into() };
    let Ok(sock) = UdpSocket::bind(local) else { return (Vec::new(), 1) };
    // Connected: only packets from this server are accepted.
    if sock.connect((server, 53)).is_err() {
        return (Vec::new(), 1);
    }
    let seed = Instant::now();
    let mut id = (std::process::id() as u16) ^ (&raw const seed as usize as u16);
    let (mut times, mut sent) = (Vec::new(), 0);
    // The first query only warms up the route.
    ask(&sock, id, DOMAINS[0]);
    for domain in DOMAINS.iter().chain(DOMAINS) {
        if cancel.load(Ordering::Relaxed) || (sent == 3 && times.is_empty()) {
            break;
        }
        id = id.wrapping_mul(31).wrapping_add(7919);
        sent += 1;
        times.extend(ask(&sock, id, domain));
        std::thread::sleep(Duration::from_millis(20));
    }
    (times, sent)
}

/// Server the connected adapter uses now, set by hand or by the router.
fn current_dns() -> Option<IpAddr> {
    let nic = network::adapters().into_iter().find(|n| n.connected)?;
    let key = format!(r"{}\{}", network::TCP4, nic.guid);
    ["NameServer", "DhcpNameServer"].iter().find_map(|v| {
        reg::lm_text(&key, v)?.split([',', ' ']).find(|s| !s.is_empty())?.parse().ok()
    })
}

pub fn dns_bench(custom: Option<IpAddr>, cancel: &AtomicBool) -> Result<Vec<DnsResult>, String> {
    let mut list: Vec<(String, IpAddr, Option<usize>, bool)> = Vec::new();
    if let Some(ip) = current_dns() {
        list.push(("In use now".into(), ip, None, true));
    }
    for (i, d) in DNS.iter().enumerate() {
        if let Some(ip) = d.v4.first().and_then(|a| a.parse().ok()) {
            list.push((d.name.into(), ip, Some(i), false));
        }
    }
    list.extend(custom.map(|ip| ("Custom".to_owned(), ip, None, false)));
    let mut out: Vec<DnsResult> = std::thread::scope(|sc| {
        let jobs: Vec<_> = list.iter().map(|(_, ip, ..)| sc.spawn(|| time_resolver(*ip, cancel))).collect();
        list.iter()
            .zip(jobs)
            .filter_map(|((name, ip, preset, current), j)| {
                let (mut t, sent) = j.join().ok()?;
                t.sort_by(f32::total_cmp);
                Some(DnsResult {
                    name: name.clone(),
                    server: ip.to_string(),
                    median: t.get(t.len() / 2).copied().unwrap_or(0.0),
                    worst: t.last().copied().unwrap_or(0.0),
                    sent,
                    answered: t.len() as u32,
                    preset: *preset,
                    current: *current,
                })
            })
            .collect()
    });
    if cancel.load(Ordering::Relaxed) {
        return Err("DNS test cancelled".into());
    }
    out.sort_by(|a, b| (a.answered == 0).cmp(&(b.answered == 0)).then(a.median.total_cmp(&b.median)));
    Ok(out)
}

/// Fastest resolver that can be applied and answered at least 90% of the time.
pub fn fastest(r: &[DnsResult]) -> Option<usize> {
    r.iter()
        .enumerate()
        .filter(|(_, d)| !d.current && d.answered > 0 && d.answered * 10 >= d.sent * 9)
        .min_by(|a, b| a.1.median.total_cmp(&b.1.median))
        .map(|(i, _)| i)
}

/// Switch every connected physical adapter to these servers; empty lists mean automatic.
pub fn dns_item(name: &str, v4: &str, v6: &str) -> QuickItem {
    QuickItem {
        id: "dns".into(),
        title: format!("DNS: {name}"),
        steps: network::adapters()
            .into_iter()
            .filter(|n| n.connected)
            .map(|n| Step::Dns { guid: n.guid, nic: n.name, v4: v4.into(), v6: v6.into() })
            .collect(),
        reboot: false,
    }
}

/// Split "1.1.1.1, 2606:4700:4700::1111" into IPv4 and IPv6 lists.
pub fn parse_servers(s: &str) -> Result<(String, String), String> {
    let (mut v4, mut v6) = (Vec::new(), Vec::new());
    for p in s.split([',', ' ', ';']).filter(|p| !p.is_empty()) {
        match p.parse::<IpAddr>() {
            Ok(a) if a.is_unspecified() || a.is_multicast() => return Err(format!("{p} cannot be a DNS server")),
            Ok(IpAddr::V4(a)) => v4.push(a.to_string()),
            Ok(IpAddr::V6(a)) => v6.push(a.to_string()),
            Err(_) => return Err(format!("{p} is not an IP address")),
        }
    }
    if v4.is_empty() && v6.is_empty() {
        return Err("Enter one or two DNS server addresses".into());
    }
    Ok((v4.join(","), v6.join(",")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statistics() {
        let t = Target { label: "a".into(), host: "h".into() };
        let s = stat(&t, "", "ICMP", &[Some(10.0), Some(14.0), None, Some(12.0), Some(13.0)]);
        assert_eq!((s.sent, s.received, s.min, s.max), (5, 4, 10.0, 14.0));
        assert_eq!((s.avg, s.loss()), (12.25, 20.0));
        assert_eq!(s.jitter, 2.5, "the gap around the lost packet does not count");
        assert_eq!(stat(&t, "", "", &[]).loss(), 100.0);
    }

    #[test]
    fn dns_packets() {
        let q = query(0x1234, "a.bc");
        assert_eq!(q[12..], [1, b'a', 2, b'b', b'c', 0, 0, 1, 0, 1]);
        let mut r = q.clone();
        assert!(!is_answer(0x1234, &r), "a query is not an answer");
        r[2] |= 0x80;
        assert!(is_answer(0x1234, &r) && !is_answer(1, &r));
        r[3] |= 3;
        assert!(!is_answer(0x1234, &r), "NXDOMAIN");
        assert!(!is_answer(0x1234, &r[..5]));
    }

    #[test]
    fn inputs() {
        assert_eq!(parse_servers("1.1.1.1, ::1").unwrap(), ("1.1.1.1".into(), "::1".into()));
        for bad in ["", "x", "0.0.0.0", "1.1.1.1;$(calc)", "300.1.1.1"] {
            assert!(parse_servers(bad).is_err(), "{bad}");
        }
        assert!(valid_host("eu.example-1.com") && !valid_host("-x") && !valid_host("a b") && !valid_host("a/b"));
    }

    #[test]
    fn fastest_ignores_unreliable_and_current() {
        let d = |median, answered, current| DnsResult {
            name: String::new(), server: String::new(), median, worst: 0.0, sent: 16, answered, preset: None, current,
        };
        assert_eq!(fastest(&[d(1.0, 16, true), d(2.0, 8, false), d(9.0, 16, false), d(5.0, 15, false)]), Some(3));
        assert_eq!(fastest(&[d(0.0, 0, false)]), None);
    }

    #[test]
    fn loopback_and_failures_and_cancel() {
        let t = |l: &str, h: &str| Target { label: l.into(), host: h.into() };
        let go = AtomicBool::new(false);
        let targets = [t("self", "127.0.0.1"), t("bad", "no-such-host.invalid")];
        let r = bench(&targets, 3, &go, &|_| {}).unwrap();
        assert_eq!((r.stats[0].received, r.stats[0].method.as_str()), (3, "ICMP"));
        assert!(r.stats[0].avg < 50.0 && r.stats[1].error.is_some());
        go.store(true, Ordering::Relaxed);
        assert!(bench(&targets[..1], 100, &go, &|_| {}).is_err());
    }
}
