//! Console de studio : decoupage du flux, messages, declencheurs, apprentissage, reglages (`ConsoleSections.cs`).

use radio_automation::remote::*;
use radio_contracts::DateTime;

use crate::common::{ms, sim_t0};
use crate::draws::{after, ticks};
use crate::lines::{Lines, Rng, bit, esc, join, or_dash, unesc};

fn byte(r: &mut Rng) -> u8 {
    r.below(256) as u8
}

fn bytes(r: &mut Rng, n: i32) -> Vec<u8> {
    let one = |r: &mut Rng| if r.one(3) { r.pick(&[0, 0xFD, 0xF8, 0xFF, 0x47]) } else { byte(r) };
    (0..n).map(|_| one(r)).collect()
}

/// Un message plausible du RM2200D (charge utile seule).
fn payload(r: &mut Rng) -> Vec<u8> {
    match r.below(7) {
        0 => vec![0x47, r.below(4) as u8, byte(r), r.below(2) as u8],
        1 | 2 => vec![0xC9, r.below(6) as u8, (r.below(8) << 4) as u8, byte(r), 0, byte(r)],
        3 => vec![0xC8, r.below(18) as u8, byte(r), byte(r), byte(r), 0xFF],
        4 => {
            let mut b: Vec<u8> = (0..14).map(|_| byte(r)).collect();
            for (at, value) in [(0, 0x50), (1, 0), (2, 0x80), (6, 0x80), (10, 0x80)] {
                b[at] = value;
            }
            b
        }
        _ => {
            let n = r.range(1, 9);
            bytes(r, n)
        }
    }
}

fn wire(payload: &[u8]) -> Vec<u8> {
    let mut wire = vec![0xFD, payload.len() as u8];
    for &b in payload {
        if b >= 0xF8 {
            wire.extend([0xF8, b & 0x0F]);
        } else {
            wire.push(b);
        }
    }
    wire
}

fn block(r: &mut Rng) -> Vec<u8> {
    let mut b = bytes(r, 16);
    b[0] = r.below(9) as u8;
    (b[1], b[14], b[15]) = (0, 0, 0);
    b
}

fn frames(o: &mut Lines, what: &str, reader: &ConsoleFrameReader, frames: &[Vec<u8>]) {
    let describe = |f: &Vec<u8>| or_dash(ConsoleMessage::parse(f).map(|m| m.describe()));
    o.add(format!(
        "{what} {} {} {} {} {}",
        reader.resyncs(),
        reader.discarded_bytes(),
        reader.buffered(),
        join(frames.iter().map(|f| console_hex::compact(f)), " "),
        join(frames.iter().map(describe), " / ")
    ));
}

#[test]
fn framing() {
    let mut o = Lines::open("framing");
    let r = &mut Rng::new(41);
    for _ in 0..150 {
        let framing = ConsoleFraming::from_value(r.below(3));
        let mut stream = Vec::new();
        for _ in 0..r.range(1, 12) {
            if r.one(4) {
                let n = r.range(1, 20);
                stream.extend(bytes(r, n));
            }
            let blocks = framing == ConsoleFraming::Blocks16 && !r.one(5);
            stream.extend(if blocks { block(r) } else { wire(&payload(r)) });
        }
        let mut reader = ConsoleFrameReader::new(framing);
        let mut rest = stream.as_slice();
        while !rest.is_empty() {
            let (chunk, after) = rest.split_at(rest.len().min(r.range(0, 40) as usize));
            rest = after;
            let read = reader.push(chunk);
            frames(&mut o, "+", &reader, &read);
            if r.one(6) {
                let read = reader.drain();
                frames(&mut o, "drain", &reader, &read);
            }
        }
        if r.one(4) {
            reader.reset();
        }
        let read = reader.flush();
        frames(&mut o, "fin", &reader, &read);
    }
    while let Some(line) = o.peek().and_then(|l| l.strip_prefix("hexa ")).map(str::to_owned) {
        let hex = line.rsplit_once(' ').unwrap().0;
        // le resultat peut lui-meme contenir des espaces : le texte d'origine est le plus long prefixe qui redonne la ligne
        let found = line
            .char_indices()
            .filter(|(_, c)| *c == ' ')
            .map(|(i, _)| &line[..i])
            .find(|text| hexa(text) == line);
        o.add(format!("hexa {}", hexa(found.unwrap_or(hex))));
    }
    for id in 0..1200 {
        if let Some((fader, offset)) = ConsoleKey::strip_of(id) {
            let key = ConsoleMessage::Key(ConsoleKey { id, pressed: true });
            o.add(format!("touche {id} {fader} {offset} {}", key.describe()));
        }
    }
    for fader in 1..=16 {
        o.add(format!("ON {fader} {}", ConsoleKey::on_key_id(fader).unwrap()));
    }
    for v in (0..0x1000).step_by(97) {
        o.add(format!("mesure {v} {:.4}", ConsoleMeters::percent(v)));
    }
    for _ in 0..60 {
        let n = r.range(16, 30);
        let mut datagram = bytes(r, n);
        if !r.one(4) {
            datagram[..4].copy_from_slice(&DhdBeacon::MAGIC);
        }
        let beacon = DhdBeacon::parse(&datagram).map(|b| format!("{} {}", b.address, b.mask));
        o.add(format!(
            "annonce {} {}",
            console_hex::compact(&datagram),
            beacon.unwrap_or("non".to_owned())
        ));
    }
    for (first, max) in [(1000, 30_000), (0, 5), (300, 100), (7, 1000)] {
        let mut backoff = ReconnectBackoff::new(ms(first), ms(max));
        let delays: Vec<_> = (0..9).map(|_| backoff.next_delay().ticks()).collect();
        o.add(format!("recul {} {}", join(delays, " "), backoff.attempts()));
    }
    for spec in o.inputs("adresse ", " -> ") {
        let read = DhdRm2200dDevice::parse_spec(&spec);
        let text = read.map_or_else(|e| e.to_string(), |p| format!("{} {} {}", p.host, p.port, p.framing.value()));
        o.add(format!("adresse {spec} -> {text}"));
    }
    for spec in o.inputs("serie ", " -> ") {
        o.add(format!("serie {spec} -> {}", SerialGpioDevice::from_spec(&spec).name()));
    }
    for line in o.inputs("broche ", " -> ") {
        let read = SerialGpioDevice::parse("g", &unesc(&line));
        o.add(format!("broche {line} -> {}", read.map_or("-".to_owned(), |t| esc(&t))));
    }
    o.finish();
}

fn hexa(text: &str) -> String {
    let source = unesc(text);
    let read = console_hex::try_parse(Some(source.as_str()).filter(|t| *t != "-"));
    format!("{text} {}", read.map_or("non".to_owned(), |b| console_hex::format(&b)))
}

pub fn rule(r: &mut Rng, id: String) -> ConsoleRule {
    let hex = |r: &mut Rng| {
        r.pick(&[None, Some("0A00"), Some("0A 01"), Some("ZZ"), Some(""), Some("FD0447000501")])
            .map(str::to_owned)
    };
    let trigger = ConsoleTriggerKind::from_value(r.below(4));
    let label = r.pick(&["", "Fader 1", "Météo"]).to_owned();
    let is_enabled = !r.one(5);
    let on_hex = hex(r);
    let on_mask_hex = r.one(4).then(|| r.pick(&["FFFF", "FF00", "FF"]).to_owned());
    let off_hex = hex(r);
    let off_mask_hex = r.one(4).then(|| r.pick(&["FFFF", "0F"]).to_owned());
    let action = ConsoleActionKind::from_value(r.below(12));
    let mode = ConsoleRuleMode::from_value(r.below(2));
    let release = ConsoleReleaseAction::from_value(r.below(2));
    let cart_index = r.range(-1, 100);
    let server_key = r.pick(&[None, Some(""), Some("direct")]).map(str::to_owned);
    let mut channel = (!r.one(4)).then(|| r.range(0, 66));
    if r.one(2) {
        channel = Some(r.range(1, 16));
    }
    let key_id = (!r.one(3)).then(|| r.pick(&[5, 15, 301, 40, 0x1234, -1, 0x12345]));
    ConsoleRule {
        id,
        label,
        is_enabled,
        trigger,
        on_hex,
        on_mask_hex,
        off_hex,
        off_mask_hex,
        action,
        mode,
        release,
        cart_index,
        server_key,
        channel,
        key_id,
    }
}

pub fn mapping_of(file: ConsoleMappingFile) -> ConsoleMapping {
    ConsoleMapping { file, storage_path: None }
}

fn signature(r: &mut Rng, seen: &[Vec<u8>]) -> ConsoleSignature {
    let bytes = r.pick(seen);
    let from = if r.one(3) { r.below(bytes.len() as i32) } else { 0 };
    let s = ConsoleSignature::new(&bytes[from as usize..], None).unwrap();
    if r.one(3) {
        s.ignoring(r.below(s.length() as i32) as usize)
    } else {
        s
    }
}

fn frame(r: &mut Rng) -> Vec<u8> {
    let payload = payload(r);
    [&[0xFD, payload.len() as u8], payload.as_slice()].concat()
}

#[test]
fn matcher() {
    let mut o = Lines::open("matcher");
    let r = &mut Rng::new(42);
    for _ in 0..60 {
        let framing = if r.one(3) { ConsoleFraming::Raw } else { ConsoleFraming::Dhd };
        let seen: Vec<_> = (0..6).map(|_| frame(r)).collect();
        let mut triggers = Vec::new();
        for _ in 0..r.range(1, 5) {
            let key = format!("t{}", r.below(6));
            triggers.push(match r.below(4) {
                0 => {
                    let (fader, on_air, with_release) = (r.below(6), r.one(2), r.one(2));
                    ConsoleTrigger::for_fader(&key, fader, on_air, with_release)
                }
                1 => {
                    let (id, with_release) = (r.below(1024), r.one(2));
                    ConsoleTrigger::for_key(&key, id, with_release)
                }
                _ => {
                    let on = signature(r, &seen);
                    let off = r.one(2).then(|| signature(r, &seen));
                    ConsoleTrigger::learned(&key, on, off)
                }
            });
        }
        let matcher = ConsoleMatcher::new(triggers.clone(), framing);
        let mut now = sim_t0();
        for _ in 0..40 {
            now = after(now, r.pick(&[0, 10, 49, 50, 51, 300, -20]));
            let mut bytes = if r.one(4) { frame(r) } else { r.pick(&seen) };
            if framing == ConsoleFraming::Raw && r.one(3) {
                bytes.truncate(r.range(1, bytes.len() as i32) as usize);
            }
            if r.one(30) {
                matcher.reset();
            }
            if r.one(30) {
                matcher.set_triggers(triggers.iter().skip(1).cloned());
            }
            let edges = matcher.feed(&bytes, now);
            let edges = edges.iter().map(|e| format!("{}:{}:{}", e.key, e.edge(), e.utc.ticks()));
            o.add(format!("{} {}", console_hex::compact(&bytes), join(edges, " ")));
        }
    }
    o.finish();
}

struct Listener {
    now: DateTime,
    framing: ConsoleFraming,
    pool: Vec<Vec<u8>>,
}

impl Listener {
    fn next(&mut self, r: &mut Rng, among: i32) -> ConsoleFrame {
        self.now = after(self.now, r.range(1, 80).into());
        let bytes = if r.one(12) {
            frame(r)
        } else {
            self.pool[r.below(among) as usize].clone()
        };
        ConsoleFrame {
            utc: self.now,
            bytes,
            framing: self.framing,
        }
    }
}

#[test]
fn learning() {
    let mut o = Lines::open("learning");
    let r = &mut Rng::new(43);
    for _ in 0..60 {
        let framing = ConsoleFraming::from_value(r.below(3));
        let mut session = LearnSession::new(framing, LearnSession::DEFAULT_BASELINE_DURATION);
        let mut listener = Listener {
            now: sim_t0(),
            framing,
            pool: (0..10).map(|_| frame(r)).collect(),
        };
        if r.one(2) {
            let recent: Vec<_> = (0..30).map(|_| listener.next(r, 5)).collect();
            session.seed_baseline(&recent, r.range(0, 5) as usize);
        }
        session.start(listener.now);
        for _ in 0..r.below(20) {
            session.feed(&listener.next(r, 4));
        }
        for _ in 0..2 {
            session.begin_gesture();
            let kept = join((0..15).map(|_| bit(session.feed(&listener.next(r, 10)))), "");
            let first = ticks(session.first_candidate_utc());
            let found = session.next_step();
            o.add(format!(
                "{} {kept} {first} {} {} {} {} {} {}",
                session.phase() as i32,
                session.noise_count(),
                session.baseline_frames(),
                session.last_step_frames(),
                session.step(),
                session.baseline_ends_utc().ticks(),
                join(found, " ")
            ));
        }
        session.finish();
        let whole = |bytes: &[u8]| ConsoleSignature::new(bytes, None).unwrap();
        let a = whole(&listener.pool[0]);
        let mut b = if r.one(3) {
            whole(&listener.pool[1])
        } else {
            let at = r.below(a.length() as i32);
            a.with_byte(at as usize, byte(r))
        };
        if r.one(4) {
            b = b.ignoring(r.below(b.length() as i32) as usize);
        }
        let field = channel_inference::detect(&a, &b).map(|f| {
            let proposed = channel_inference::propose_all(&a, &f, 3..=16);
            let proposed = proposed.iter().map(|(channel, s)| format!("{channel}={}", s.compact_hex()));
            format!("{} {} {} {}", f.byte_index, f.step, f.base_value, join(proposed, " "))
        });
        o.add(or_dash(field));
    }
    o.finish();
}

fn trigger_text(t: &ConsoleTrigger) -> String {
    let fields = [
        t.kind.value().to_string(),
        or_dash(t.fader),
        or_dash(t.key_id),
        bit(t.with_release).to_string(),
        or_dash(t.on.as_ref()),
        or_dash(t.off.as_ref()),
    ];
    fields.join(" ")
}

#[test]
fn mapping() {
    let mut o = Lines::open("mapping");
    let r = &mut Rng::new(44);
    for _ in 0..200 {
        let mut m = mapping_of(ConsoleMappingFile {
            driver: ConsoleDriver::from_value(r.below(2)),
            host: r.pick(&["192.168.1.50", "", "console lan"]).to_owned(),
            port: r.range(-5, 66_000),
            ..Default::default()
        });
        for _ in 0..r.below(4) {
            let id = format!("r{}", r.below(3));
            m.rules.push(rule(r, id));
        }
        o.add(m.validate().join(" / "));
        for x in &m.rules {
            o.add(format!(
                "  {} | {} | {}{}{} | {}",
                console_labels::trigger_text(x),
                console_labels::describe(x),
                bit(x.is_learned()),
                bit(x.has_release()),
                bit(x.release_matters()),
                or_dash(x.to_trigger().as_ref().map(trigger_text))
            ));
        }
        o.add(format!("  {}", join(m.triggers().map(|t| t.key), " ")));
    }
    for host in o.inputs("hote\t", "\t") {
        let m = mapping_of(ConsoleMappingFile {
            driver: ConsoleDriver::DhdRm2200d,
            host: host.clone(),
            ..Default::default()
        });
        let verdict = match m.validate().first() {
            None => "ok",
            Some(e) if e.contains("illisible") => "non",
            Some(_) => "vide",
        };
        o.add(format!("hote\t{host}\t{verdict}"));
    }
    o.finish();
}
