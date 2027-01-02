use super::*;
use sha2::{Digest, Sha256};
use std::io::Seek;
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().canonicalize()?.join(id());
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn block_limits_offsets_raw_sha_and_compression() -> Result<()> {
    for n in [1, BLOCK - 1, BLOCK, BLOCK + 1] {
        let raw = vec![42; n];
        let (buf, compressed) = blocks::compress("a.txt", &raw)?;
        let packet = |digest: String| {
            let mut p = Packet::new(
                &id(),
                0,
                json!({"kind":"TransferBlock","block_id":0,"raw_len":n,"offset":0,"compressed":compressed,"block_sha256":digest,"wire_len":buf.len()}),
            );
            p.bytes = buf.clone();
            p
        };
        if n > BLOCK {
            assert!(blocks::unpack(packet(hash(&raw)), 0, n).is_err());
            continue;
        }
        assert_eq!(blocks::unpack(packet(hash(&raw)), 0, n)?, raw);
        assert!(blocks::unpack(packet(hash(&raw)), 1, n).is_err());
        if compressed {
            assert!(blocks::unpack(packet(hash(&buf)), 0, n).is_err());
            let mut p = packet(hash(&raw));
            p.body["raw_len"] = json!(n - 1);
            assert!(blocks::unpack(p, 0, n - 1).is_err());
        }
    }
    for ext in ["xz", "gz", "ZIP", "7z", "rar", "bz2", "TGZ", "png", "JpG"] {
        assert!(!blocks::compress(&format!("data.{ext}"), &[42; 500])?.1);
    }
    Ok(())
}

#[test]
fn resume_prefix_and_unrelated_replacement() -> Result<()> {
    let root = Scratch::new()?;
    let d = Directory::open(&root.0, &[])?;
    let mut stage = d.stage("target")?;
    stage.file.write_all(b"part-tail")?;
    let mut sha = Sha256::new();
    sha.update(b"part");
    let mut point = resume::Point::new(4, &sha);
    point.verify(&mut stage.file, || Ok(()))?;
    assert_eq!(stage.file.stream_position()?, 4);
    point.next_block = 5;
    assert!(point.verify(&mut stage.file, || Ok(())).is_err());
    point.next_block = 1;
    point.prefix_sha256 = hash(b"evil");
    assert!(point.verify(&mut stage.file, || Ok(())).is_err());
    let mut record = resume::Record {
        target: "target".into(),
        source: id(),
        temp: stage.temp.clone(),
        identity: storage::identity(&stage.file)?,
        point,
        modified: 0,
        replace: None,
        committed: None,
    };
    let j = resume::Journal::new("cert1", &id(), 0, &d, "target")?;
    let key = id();
    let a = resume::Journal::new("cert1", &key, 0, &d, "target")?;
    a.save(&record)?;
    assert!(
        j.load()?.is_none()
            && resume::Journal::new("cert2", &key, 0, &d, "target")?
                .load()?
                .is_none()
    );
    stage.committed = true;
    drop(stage);
    resume::Journal::reap("cert2", &d, || Ok(()))?;
    assert!(a.load()?.is_some());
    fs::write(root.0.join("unrelated.part"), "safe")?;
    resume::Journal::reap("cert1", &d, || Ok(()))?;
    assert!(a.load()?.is_none() && !root.0.join(&record.temp).exists());
    assert_eq!(fs::read(root.0.join("unrelated.part"))?, b"safe");
    fs::write(root.0.join(&record.temp), b"part-tail")?;
    record.identity = id();
    assert!(j.open(&d, &record).is_err());
    assert_eq!(fs::read(root.0.join(record.temp))?, b"part-tail");
    Ok(())
}

#[test]
fn long_names_survive_browse_and_unsupported_children_are_counted() -> Result<()> {
    let root = Scratch::new()?;
    let long = format!("{}.txt", "文".repeat(80));
    for name in [long.as_str(), "ok.txt", "io.yuanlian.remote.keys"] {
        fs::write(root.0.join(name), "test")?;
    }
    let dir = Directory::open(&root.0, &[])?;
    let page = browse::Catalog::default().page(&dir, Query::default(), || true)?;
    assert!(page.entries.iter().any(|e| e.name == long));
    assert_eq!(page.issues, 1);
    let (names, failed) = manifest::children(&dir, true, || Ok(()))?;
    assert_eq!(names, ["ok.txt", long.as_str()]);
    assert_eq!(failed, 1);
    let (legacy, failed) = manifest::children(&dir, false, || Ok(()))?;
    assert_eq!(legacy, ["ok.txt"]);
    assert_eq!(failed, 2);
    assert!(manifest::children(&dir, true, || anyhow::bail!("CANCELLED")).is_err());
    assert!(storage::name(&format!(".{}", "文".repeat(254))));
    assert!(!storage::name(&format!(".{}", "文".repeat(255))));
    Ok(())
}

#[test]
fn browse_limits_sort_filter_cancel_stale() -> Result<()> {
    let root = Scratch::new()?;
    let dir = Directory::open(&root.0, &[])?;
    for (n, b) in [
        ("abc.txt", "1"),
        ("中文.txt", "123"),
        ("Straße.jpg", "12"),
        (".hidden", "4"),
    ] {
        fs::write(root.0.join(n), b)?;
    }
    fs::create_dir(root.0.join("folder"))?;
    fs::write(root.0.join("folder/abc.txt"), "0")?;
    let mut catalog = browse::Catalog::default();
    let q = Query {
        sort_by: Sort::Size,
        descending: true,
        page_size: 2,
        ..Default::default()
    };
    let p = catalog.page(&dir, q.clone(), || true)?;
    assert!(p.entries[0].stat.dir);
    assert_eq!(p.entries[1].name, "中文.txt");
    let q2 = Query {
        cursor: p.next_cursor,
        ..q.clone()
    };
    assert_eq!(
        catalog.page(&dir, q2.clone(), || true)?.entries[0].name,
        "Straße.jpg"
    );
    assert!(catalog.page(&dir, q2, || true).is_err());
    assert!(catalog.page(&dir, q, || false).is_err());
    let mut filter = |needle: &str| {
        catalog.page(
            &dir,
            Query {
                name_filter: needle.into(),
                ..Default::default()
            },
            || true,
        )
    };
    assert!(filter(&"x".repeat(129)).is_err());
    for needle in ["STRASSE", "ABC", "中文", "STRASSE"] {
        assert_eq!(filter(needle)?.entries.len(), 1);
    }
    assert!(filter("a").is_err());
    assert_eq!(browse::folded("É"), browse::folded("e\u{301}"));
    Ok(())
}

#[test]
fn deletion_requires_current_tree_and_one_time_token() -> Result<()> {
    let root = Scratch::new()?;
    let mut local = Local::default();
    fs::create_dir(root.0.join("dir"))?;
    let del = |confirm_token| Operation {
        op_id: id(),
        parent: Default::default(),
        action: Action::Delete {
            target: "dir".into(),
            recursive: true,
            confirm_token,
        },
    };
    let token = local.operate(&root.0, del(None))?.confirm_token;
    fs::write(root.0.join("dir/new"), "safe")?;
    assert!(local.operate(&root.0, del(token)).is_err());
    let next = local.operate(&root.0, del(None))?.confirm_token;
    assert_eq!(local.operate(&root.0, del(next.clone()))?.affected, 2);
    assert!(local.operate(&root.0, del(next)).is_err());
    Ok(())
}
