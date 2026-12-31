use super::*;
#[test]
fn default_off_and_limits() {
    assert!(!crate::host_config::Config::default().terminal_enabled);
    assert_eq!(TAGS as u64 * WINDOW, 128 * 1024);
    assert!(WINDOW <= 65536);
}
#[test]
fn ack_and_gaps() -> Result<()> {
    let mut t = Tx::new(0);
    t.sent = WINDOW;
    assert_eq!(t.available(), 0);
    assert!(t.apply(WINDOW + 1, WINDOW).is_err());
    t.apply(4096, WINDOW)?;
    t.apply(4096, WINDOW)?;
    assert_eq!(t.available(), 4096);
    assert!(t.apply(4095, WINDOW).is_err());
    assert!(t.apply(4096, 65537).is_err());
    let mut r = Rx::new(0);
    r.receive(0, 10)?;
    assert!(r.receive(0, 10).is_err() && r.receive(11, 1).is_err() && r.consume(11).is_err());
    Ok(())
}
#[test]
fn compression_and_raw_limits() -> Result<()> {
    let a = Address::tab(&id());
    for n in [511, 512, 513, 4096, 16384] {
        let raw = vec![55; n];
        let p = a.data(Direction::Output, 0, &raw, false, false)?;
        assert_eq!(p.body["compressed"], n > 512);
        assert_eq!(wire::decode(p, 16384)?.data, raw);
    }
    let mut p = a.data(Direction::Output, 0, &[9; 513], false, false)?;
    p.body["raw_len"] = serde_json::json!(999999);
    assert!(wire::decode(p, 4096).is_err());
    let mut p = a.packet(TerminalOpen {
        open_id: id(),
        last_output_offset: None,
        rows: 24,
        cols: 80,
    })?;
    p.body["command"] = serde_json::json!("disallowed");
    assert!(wire::decode(p, 4096).is_err());
    Ok(())
}
#[test]
fn tail_truncation() -> Result<()> {
    let mut r = replay::Tail::default();
    let bytes = "终端测试\x1b[0m".repeat(2048);
    for part in bytes.as_bytes().chunks(3) {
        r.append(part)
    }
    let (from, b) = r.snapshot(0)?;
    assert_eq!(b.len(), 8192);
    assert_eq!(Vec::from(b), bytes.as_bytes()[from as usize..]);
    assert!(r.snapshot(r.end + 1).is_err());
    Ok(())
}
