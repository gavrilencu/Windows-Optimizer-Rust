//! Network & Ping Lab page: latency before/after and DNS resolver comparison.

use std::net::IpAddr;

use eframe::egui::{self, Color32, CornerRadius, FontId, Rect, Ui, pos2, vec2};

use super::performance::strip;
use super::theme::{self, rich, Tip, Icon, Look, badge, bold, button, button_as, muted, notice, section, status, pal};
use super::{App, page};
use crate::net_bench::{self, BenchRun, DnsResult, Saved, Stat, Target};
use crate::network::DNS;
use crate::worker::Job;

// Checked for colour-blind separation and contrast on the card background.
const BEFORE: Color32 = Color32::from_rgb(217, 89, 38);
const AFTER: Color32 = Color32::from_rgb(57, 135, 229);

pub(super) struct Lab {
    pub saved: Saved,
    pub after: Option<BenchRun>,
    pub samples: u32,
    /// The running benchmark becomes the baseline.
    pub as_baseline: bool,
    pub label: String,
    pub host: String,
    pub dns: Vec<DnsResult>,
    pub custom: String,
}

impl Lab {
    pub fn new(saved: Saved) -> Self {
        Self {
            saved,
            after: None,
            samples: 20,
            as_baseline: false,
            label: String::new(),
            host: String::new(),
            dns: Vec::new(),
            custom: String::new(),
        }
    }
}

fn find<'a>(run: Option<&'a BenchRun>, host: &str) -> Option<&'a Stat> {
    run?.stats.iter().find(|s| s.host == host && s.received > 0)
}

/// Difference that is larger than the noise of the two runs.
fn verdict(b: &Stat, a: &Stat) -> (String, Color32) {
    let d = a.avg - b.avg;
    let noise = b.jitter.max(a.jitter).max(1.0);
    if a.method != b.method {
        ("not comparable".into(), pal().muted)
    } else if d.abs() <= noise {
        (format!("{d:+.1} ms, within noise"), pal().muted)
    } else if d < 0.0 {
        (format!("{d:+.1} ms, faster"), pal().green)
    } else {
        (format!("{d:+.1} ms, slower"), pal().amber)
    }
}

impl App {
    pub(super) fn lab_page(&mut self, ui: &mut Ui) {
        page(ui, "lab", |ui| {
            self.bench_card(ui);
            self.dns_card(ui);
        });
    }

    fn save_lab(&mut self) {
        if let Err(e) = net_bench::save(&self.env, &self.lab.saved) {
            self.note(e, pal().amber);
        }
    }

    pub(super) fn bench_done(&mut self, run: BenchRun) {
        self.bench_log.latency.push(run.clone());
        if self.lab.as_baseline {
            self.lab.saved.baseline = Some(run.clone());
            self.bench_log.baseline = Some(run);
            self.lab.after = None;
            self.save_lab();
        } else {
            self.lab.after = Some(run);
        }
    }

    fn bench_card(&mut self, ui: &mut Ui) {
        section(ui, "Latency benchmark");
        let idle = !self.worker.busy;
        ui.horizontal(|ui| {
            let ready = idle && !self.lab.saved.targets.is_empty();
            let mut run = None;
            let has = self.lab.saved.baseline.is_some();
            if button(ui, if has { Icon::ArrowClockwise } else { Icon::Play }, "Measure before", !has, ready).clicked() {
                run = Some(true);
            }
            if button(ui, Icon::Play, "Measure after", has, ready && has).clicked() {
                run = Some(false);
            }
            if let Some(b) = run {
                self.lab.as_baseline = b;
                self.start(Job::Bench { targets: self.lab.saved.targets.clone(), samples: self.lab.samples });
            }
            ui.add_space(8.0);
            ui.label(muted("Pings per server"));
            theme::choice(ui, &mut self.lab.samples, &[(10, "10"), (20, "20"), (50, "50"), (100, "100")]);
            if self.worker.busy && button(ui, Icon::Dismiss, "Cancel test", false, true).clicked() {
                self.worker.cancel();
            }
        });
        ui.label(muted(match &self.lab.saved.baseline {
            Some(b) => format!("Baseline from {}, {} pings each. It is kept across restarts.", b.time, b.samples),
            None => "Measure before you change anything, apply your tweaks, restart if asked, then measure after.".into(),
        }));

        let mut remove = None;
        let (before, after) = (self.lab.saved.baseline.clone(), self.lab.after.clone());
        let (before, after) = (before.as_ref(), after.as_ref());
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let gap = if ui.available_width() < 700.0 { 10.0 } else { 22.0 };
            egui::Grid::new("bench").num_columns(9).spacing([gap, 9.0]).show(ui, |ui| {
                let measured = before.is_some() || after.is_some();
                let heads: &[&str] = if measured { &["Server", "Run", "Min", "Average", "Max", "Jitter", "Loss", "Change", ""] } else { &["Server", "Address", ""] };
                for h in heads {
                    ui.label(muted(*h));
                }
                ui.end_row();
                for (i, t) in self.lab.saved.targets.iter().enumerate() {
                    let rows: Vec<_> = [("Before", before), ("After", after)]
                        .into_iter()
                        .filter_map(|(n, r)| Some((n, r?.stats.iter().find(|s| s.host == t.host)?)))
                        .collect();
                    let name = |ui: &mut Ui| { ui.label(t.label.as_str()).tip(&t.host); };
                    let del = |ui: &mut Ui| {
                        theme::icon_button(ui, Icon::Dismiss, &format!("Remove {}", t.label), idle).clicked()
                    };
                    if rows.is_empty() {
                        name(ui);
                        ui.label(muted(t.host.as_str()));
                        for _ in 0..if measured { 6 } else { 0 } {
                            ui.label("");
                        }
                        if del(ui) {
                            remove = Some(i);
                        }
                        ui.end_row();
                    }
                    for (n, (run, s)) in rows.iter().enumerate() {
                        if n == 0 { name(ui) } else { ui.label(""); }
                        ui.label(muted(*run));
                        if let Some(e) = &s.error {
                            ui.colored_label(pal().amber, theme::tr(e));
                            for _ in 0..4 {
                                ui.label("");
                            }
                        } else {
                            ui.label(format!("{:.1}", s.min));
                            ui.label(bold(format!("{:.1} ms", s.avg), 13.5));
                            ui.label(format!("{:.1}", s.max));
                            ui.label(format!("{:.1}", s.jitter));
                            let loss = format!("{:.0}%", s.loss());
                            if s.loss() > 0.0 { ui.colored_label(pal().amber, loss) } else { ui.label(loss) };
                        }
                        ui.horizontal(|ui| {
                            if n == 1 && let (Some(b), Some(a)) = (find(before, &t.host), find(after, &t.host)) {
                                let (text, c) = verdict(b, a);
                                ui.label(rich(text).size(12.5).color(c));
                            }
                            if s.method == "TCP" {
                                badge(ui, "TCP", pal().muted).tip("This server ignores pings, so the time to open a connection was measured");
                            }
                        });
                        if n == 0 {
                            if del(ui) {
                                remove = Some(i);
                            }
                        } else {
                            ui.label("");
                        }
                        ui.end_row();
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.lab.label).hint_text(theme::tr("Name")).desired_width(120.0).margin(egui::Margin::symmetric(12, 8)));
                ui.add(egui::TextEdit::singleline(&mut self.lab.host).hint_text(theme::tr("Game server address or IP")).desired_width((ui.available_width() - 310.0).clamp(110.0, 230.0)).margin(egui::Margin::symmetric(12, 8)));
                if button(ui, Icon::Add, "Add server", false, idle).clicked() {
                    self.add_target();
                }
                if button_as(ui, Icon::ArrowReset, "Default list", Look::Quiet, idle).clicked() {
                    self.lab.saved.targets = net_bench::default_targets();
                    self.save_lab();
                }
            });
        });
        if let Some(i) = remove {
            self.lab.saved.targets.remove(i);
            self.save_lab();
        }
        self.latency_chart(ui);
    }

    pub(super) fn add_target(&mut self) {
        let host = self.lab.host.trim().to_lowercase();
        if !net_bench::valid_host(&host) {
            self.note("Enter a server name or IPv4 address, without http:// or a port", pal().amber);
        } else if self.lab.saved.targets.iter().any(|t| t.host == host) {
            self.note("That server is already in the list", pal().amber);
        } else if self.lab.saved.targets.len() >= 16 {
            self.note("The list is full (16 servers)", pal().amber);
        } else {
            let label = self.lab.label.trim();
            let label = if label.is_empty() { host.clone() } else { label.chars().take(24).collect() };
            self.lab.saved.targets.push(Target { label, host });
            self.lab.label.clear();
            self.lab.host.clear();
            self.save_lab();
        }
    }

    /// Paired horizontal bars, one scale from zero. The table above holds the same numbers.
    fn latency_chart(&self, ui: &mut Ui) {
        let (before, after) = (self.lab.saved.baseline.as_ref(), self.lab.after.as_ref());
        let rows: Vec<_> = self
            .lab
            .saved
            .targets
            .iter()
            .map(|t| (t, find(before, &t.host), find(after, &t.host)))
            .filter(|(_, b, a)| b.is_some() || a.is_some())
            .collect();
        let max = rows.iter().flat_map(|(_, b, a)| [*b, *a]).flatten().map(|s| s.avg).fold(0.0, f32::max);
        if rows.is_empty() || max <= 0.0 {
            return;
        }
        ui.add_space(6.0);
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(bold("Average latency, ms (shorter is better)", 14.0));
                for (c, l) in [(BEFORE, "Before"), (AFTER, "After")] {
                    let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(2), c);
                    ui.label(muted(l));
                }
            });
            for (t, b, a) in rows {
                let bars: Vec<_> = [(b, BEFORE), (a, AFTER)].into_iter().filter_map(|(s, c)| Some((s?, c))).collect();
                let (rect, resp) = strip(ui, bars.len() as f32 * 14.0 + 10.0);
                let p = ui.painter();
                if resp.hovered() {
                    p.rect_filled(rect, CornerRadius::same(4), pal().stripe);
                }
                let name = p.layout(t.label.clone(), FontId::proportional(12.5), pal().text, 116.0);
                p.galley(pos2(rect.left(), rect.center().y - name.size().y / 2.0), name, pal().text);
                let x0 = rect.left() + 124.0;
                let scale = (rect.right() - 60.0 - x0).max(20.0) / max;
                for (i, (s, c)) in bars.iter().enumerate() {
                    let y = rect.top() + 5.0 + i as f32 * 14.0;
                    let bar = Rect::from_min_size(pos2(x0, y), vec2((s.avg * scale).max(2.0), 12.0));
                    // Square at the baseline, rounded at the data end.
                    p.rect_filled(bar, CornerRadius { nw: 0, sw: 0, ne: 4, se: 4 }, *c);
                    p.text(pos2(bar.right() + 6.0, bar.center().y), egui::Align2::LEFT_CENTER, format!("{:.1}", s.avg), FontId::proportional(11.5), pal().text);
                }
                p.vline(x0, rect.y_range(), egui::Stroke::new(1.0, theme::pal().border));
                resp.on_hover_ui_at_pointer(|ui| {
                    ui.label(bold(t.label.as_str(), 13.5));
                    for (n, s) in [("Before", b), ("After", a)] {
                        if let Some(s) = s {
                            ui.label(rich(format!("{n}: {:.1} ms average, {:.1}-{:.1}, jitter {:.1}, loss {:.0}%", s.avg, s.min, s.max, s.jitter, s.loss())));
                        }
                    }
                });
            }
        });
    }

    fn apply_dns(&mut self, name: &str, v4: &str, v6: &str) {
        let item = net_bench::dns_item(name, v4, v6);
        if item.steps.is_empty() {
            self.note("No connected physical network adapter was found", pal().amber);
            return;
        }
        // "In use now" would be out of date.
        self.lab.dns.clear();
        self.start(Job::Quick { items: vec![item], restore_point: false });
    }

    fn dns_card(&mut self, ui: &mut Ui) {
        section(ui, "DNS servers");
        ui.label(muted("DNS decides how fast a site or server name is looked up. It does not change ping once you are in a game."));
        if self.env.domain.is_some() {
            notice(ui, Icon::Warning, pal().amber, "This is a domain PC. Public DNS can break access to company resources.");
        }
        let can = self.can_change();
        let best = net_bench::fastest(&self.lab.dns);
        let mut apply = None;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(rich("Custom DNS"));
                ui.add(egui::TextEdit::singleline(&mut self.lab.custom).hint_text(theme::tr("e.g. 76.76.2.0, 76.76.10.0")).desired_width(230.0).margin(egui::Margin::symmetric(12, 8)));
                if button(ui, Icon::Checkmark, "Apply custom", false, can).clicked() {
                    match net_bench::parse_servers(&self.lab.custom) {
                        Ok((a, b)) => apply = Some(("Custom".to_owned(), a, b)),
                        Err(e) => self.note(e, pal().amber),
                    }
                }
            });
            ui.horizontal(|ui| {
                if button(ui, Icon::TopSpeed, "Test DNS speed", true, !self.worker.busy).clicked() {
                    let first = self.lab.custom.split([',', ' ', ';']).find(|p| !p.is_empty()).map(str::parse::<IpAddr>);
                    match first {
                        Some(Err(_)) => self.note("The custom DNS address is not valid", pal().amber),
                        other => self.start(Job::DnsBench(other.and_then(Result::ok))),
                    }
                }
                if button(ui, Icon::ArrowClockwise, "Flush DNS cache", false, can).clicked() {
                    self.start(Job::FlushDns);
                }
                if button(ui, Icon::ArrowReset, "Back to automatic (DHCP)", false, can).clicked() {
                    apply = Some((DNS[0].name.to_owned(), String::new(), String::new()));
                }
            });
            if self.lab.dns.is_empty() {
                return;
            }
            ui.separator();
            egui::Grid::new("dns").num_columns(6).spacing([28.0, 9.0]).show(ui, |ui| {
                for h in ["Resolver", "Server", "Typical", "Slowest", "Answered", ""] {
                    ui.label(muted(h));
                }
                ui.end_row();
                for (i, d) in self.lab.dns.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let l = ui.label(d.name.as_str());
                        if let Some(p) = d.preset {
                            l.tip(DNS[p].note);
                        }
                        if best == Some(i) {
                            status(ui, "Fastest", pal().green);
                        }
                    });
                    ui.label(muted(d.server.as_str()));
                    if d.answered == 0 {
                        ui.colored_label(pal().amber, theme::tr("no answer"));
                        ui.label("");
                    } else {
                        ui.label(bold(format!("{:.1} ms", d.median), 13.5));
                        ui.label(format!("{:.1} ms", d.worst));
                    }
                    ui.label(rich(format!("{} of {}", d.answered, d.sent)));
                    if d.current {
                        ui.label("");
                    } else {
                        let look = if best == Some(i) { Look::Primary } else { Look::Plain };
                        let r = button_as(ui, Icon::Checkmark, &format!("Apply {}", d.name), look, can && d.answered > 0);
                        if r.clicked() {
                            apply = match d.preset {
                                Some(p) => Some((d.name.clone(), DNS[p].v4.join(","), DNS[p].v6.join(","))),
                                // Use everything typed in the box, not only the tested address.
                                None => net_bench::parse_servers(&self.lab.custom).ok().map(|(a, b)| ("Custom".into(), a, b)),
                            };
                        }
                    }
                    ui.end_row();
                }
            });
            ui.label(muted("A gap of 1-2 ms is not noticeable. Quad9 blocks malware sites; AdGuard also blocks ads."));
        });
        if let Some((name, v4, v6)) = apply {
            self.apply_dns(&name, &v4, &v6);
        }
    }
}
