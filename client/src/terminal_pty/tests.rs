use super::*;
use std::io::{Read, Write};
#[test]
fn size_limits() {
    assert!(Size::new(0, 80).is_err() && Size::new(300, 500).is_err());
    assert_ne!(Size::new(2, 2).unwrap().temporary().cols, 2);
}
#[test]
#[cfg(windows)]
#[ignore = "requires an elevated interactive Windows runner"]
fn elevated_desktop_denies_terminal() {
    let error = identity().expect_err("elevated process must not be allowed to start a terminal");
    assert_eq!(error.to_string(), ELEVATED_NOTICE);
}

#[test]
#[ignore = "opens the current user's local PTY"]
fn user_shell() -> Result<()> {
    let size = Size::new(32, 120)?;
    let Pty {
        mut reader,
        mut writer,
        mut process,
        ..
    } = spawn(size)?;
    let read = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = reader.read_to_end(&mut bytes);
        bytes
    });
    process.resize(size.temporary())?;
    process.resize(size)?;
    #[cfg(windows)]
    let command = "[Console]::WriteLine('远联'+'回环');exit 17\r";
    #[cfg(unix)]
    let command = "printf '远联%s\\n' '回环'; exit 17\r";
    std::thread::sleep(std::time::Duration::from_millis(1000));
    writer.write_all(command.as_bytes())?;
    let mut code = None;
    for _ in 0..200 {
        code = process.status()?;
        if code.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    process.stop();
    drop(writer);
    let out = read.join().unwrap();
    ensure!(
        code == Some(17) && String::from_utf8_lossy(&out).contains("远联回环"),
        "退出码 {code:?}，输出 {} 字节",
        out.len()
    );
    Ok(())
}
