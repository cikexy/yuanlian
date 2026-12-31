mod backend;
use super::*;
use std::{fs, io::Write};
#[test]
fn raw_sha_offset_credit_and_corruption() {
    use sha2::{Digest, Sha256};
    let mut p = Packet::new(
        &id(),
        0,
        json!({"kind":"TransferBlock","block_id":0,"offset":0,"raw_len":1,"wire_len":1,"compressed":false,"block_sha256":data_encoding::HEXLOWER.encode(&Sha256::digest([11u8]))}),
    );
    p.bytes.push(11);
    assert!(job::validate_block(&p, 0, 1, 1).is_ok());
    assert!(job::validate_block(&p, 0, 1, 0).is_err());
    assert!(job::validate_block(&p, 1, 1, 2).is_err());
    assert!(job::validate_block(&p, u64::MAX, 1, 2).is_err());
    p.bytes[0] = 10;
    assert!(job::validate_block(&p, 0, 1, 1).is_err());
}
#[test]
fn forbidden_components() {
    for bad in [
        "",
        ".",
        "..",
        "C:",
        "C:/a",
        "a/b",
        "..\\b",
        "nul.txt",
        "COM1",
        "a:ads",
        "a ",
        "a.",
        "a\0b",
        ".yl-internal.part",
        "io.yuanlian.remote.keys",
        ".COM¹.txt",
    ] {
        assert!(!storage::name(bad), "{bad:?}");
    }
    assert!(storage::name("中文文件.bin"));
    assert!(storage::name(".hidden"));
}
#[test]
fn exclusive_commit_staging_and_hardlinks() -> Result<()> {
    let dir = std::env::temp_dir().canonicalize()?.join(id());
    fs::create_dir(&dir)?;
    let file = dir.join("kept");
    fs::write(dir.join(".other.part"), b"other")?;
    {
        let d = Directory::open(&dir, &[])?;
        {
            let mut part = d.stage("kept")?;
            part.file.write_all(b"new")?;
            fs::write(&file, b"preserve")?;
            assert!(part.commit().is_err());
        }
        assert_eq!(fs::read(&file)?, b"preserve");
        assert_eq!(fs::read_dir(&dir)?.count(), 2);
        fs::hard_link(&file, dir.join("link"))?;
        assert!(d.source("link").is_err());
        assert!(d.list()?.is_empty());
        assert!(Directory::open(&dir, &["..".into()]).is_err());
        for n in [0, 1, BLOCK - 1, BLOCK, BLOCK + 1] {
            let mut part = d.stage(&format!("test{n}"))?;
            part.file.write_all(&vec![4; n])?;
            part.commit()?;
            drop(part);
            assert_eq!(fs::read(dir.join(format!("test{n}")))?, vec![4; n]);
        }
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}
