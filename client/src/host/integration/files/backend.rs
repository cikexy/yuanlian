use super::*;
use crate::{fs_transfer::*, session_ext::id};
use anyhow::{Result, ensure};
use tokio::time::timeout;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "local encrypted relay fixture. Set YUANLIAN_TEST_LAN or YUANLIAN_TEST_WAN for direct mode"]
async fn batch() -> Result<()> {
    timeout(Duration::from_secs(400), fixture(true, true)).await?
}

async fn run(mut t: Ticket, direct: bool) -> Result<()> {
    if !direct {
        wait(|| t.progress().relay || !matches!(t.progress().state.as_str(), "排队" | "扫描"))
            .await;
        if t.progress().relay {
            t.allow_relay()?;
        }
    }
    let p = t.wait().await?;
    eprintln!(
        "batch completed={} raw={} wire={} first={:?}",
        p.completed, p.bytes, p.wire, p.first_block
    );
    Ok(())
}
pub(crate) async fn exercise(
    dir: &Path,
    state: &Arc<HostState>,
    viewer: &control::State,
    direct: bool,
) -> Result<Option<(Batch, u64, u64)>> {
    let key = format!("{} · 987654321", state.config_snapshot().server);
    let fp = state.history.pins()[&key].clone();
    let host = dir.join("host");
    let local = dir.join("local");
    let recv = dir.join("recv");
    for d in [&host, &local, &recv] {
        fs::create_dir(d)?
    }
    state
        .history
        .set_folders(&key, &fp, vec![crate::transfer::approved_root(&host)?])?;
    let client = viewer.lock().unwrap().file_backend.clone().unwrap();
    wait(|| client.direct() == Some(direct)).await;
    let roots = client.list(Location::default()).await?;
    let loc = Location {
        root_id: roots[0].root_id.clone(),
        components: vec![],
    };
    let spec = |direction, base: &Path, selection: &[&str]| Batch {
        direction,
        local: base.into(),
        remote: loc.clone(),
        selection: selection.iter().map(|x| x.to_string()).collect(),
        key: id(),
    };
    let upload = Direction::Upload;
    let download = Direction::Download;
    let query = || Query {
        location: loc.clone(),
        ..Default::default()
    };
    let op = |action| Operation {
        op_id: id(),
        parent: loc.clone(),
        action,
    };
    ensure!(
        client
            .operate(op(Action::Mkdir {
                new_name: "deny".into()
            }))
            .await
            .is_err()
    );
    let mut access = state.config_snapshot().file_access;
    ensure!(!access.hidden);
    let child = local.join(".hidden-local");
    fs::create_dir_all(&child)?;
    fs::write(child.join("nested.txt"), b"fixture")?;
    let mut picker = crate::fs_transfer::Local::default();
    ensure!(picker.page(&child, Query::default())?.entries.len() == 1);
    ensure!(
        client
            .page(
                id(),
                Query {
                    show_hidden: true,
                    ..query()
                }
            )
            .await
            .is_err()
    );
    access.manage = true;
    access.hidden = true;
    crate::host_ops::set_file_access(state, access)
        .map_err(|e| anyhow::anyhow!(e.message().to_owned()))?;
    let create = op(Action::Mkdir {
        new_name: "test".into(),
    });
    client.operate(create.clone()).await?;
    client.operate(create).await?;
    let entries = client.page(id(), query()).await?.entries;
    ensure!(entries.len() == 1);
    client
        .operate(op(Action::Rename {
            target: "test".into(),
            new_name: "renamed".into(),
            expected_revision: entries[0].stat.revision.clone(),
        }))
        .await?;
    let del = |confirm_token| {
        op(Action::Delete {
            target: "renamed".into(),
            recursive: true,
            confirm_token,
        })
    };
    let token = client.operate(del(None)).await?.confirm_token;
    fs::write(host.join("renamed/changed"), b"changed")?;
    ensure!(client.operate(del(token)).await.is_err());
    let plan = client.operate(del(None)).await?;
    ensure!(plan.count == 2);
    ensure!(client.operate(del(plan.confirm_token)).await?.affected == 2);
    fs::write(host.join(".hidden"), "private")?;
    ensure!(client.page(id(), query()).await?.entries.is_empty());
    ensure!(
        client
            .page(
                id(),
                Query {
                    show_hidden: true,
                    ..query()
                }
            )
            .await?
            .entries
            .len()
            == 1
    );
    fs::create_dir_all(local.join("目录/空目录"))?;
    let long = format!("{}.txt", "文".repeat(80));
    let unsupported = "io.yuanlian.remote.keys";
    fs::write(local.join("目录").join(&long), b"long")?;
    fs::write(local.join("目录").join(unsupported), b"excluded")?;
    fs::write(
        local.join("目录/a.txt"),
        b"yl-synthetic-file-body".repeat(3200),
    )?;
    fs::write(local.join("yl-marker.bin"), b"marker")?;
    fs::write(host.join("down.txt"), b"remote")?;
    let names = ["目录", "yl-marker.bin"];
    let up = client.submit(spec(upload, &local, &names))?;
    let down = client.submit(spec(download, &recv, &["down.txt"]))?;
    tokio::try_join!(run(up, direct), run(down, direct))?;
    ensure!(fs::read(host.join("目录").join(&long))? == b"long");
    ensure!(!host.join("目录").join(unsupported).exists());
    fs::write(host.join("目录").join(unsupported), b"excluded")?;
    ensure!(host.join("目录/空目录").is_dir() && fs::read(recv.join("down.txt"))? == b"remote");
    let mut mixed = client.submit(spec(download, &recv, &names))?;
    if !direct {
        wait(|| mixed.progress().relay).await;
        mixed.allow_relay()?;
    }
    let progress = mixed.wait().await?;
    ensure!(progress.failed == 1 && progress.name_error.contains("目录"));
    ensure!(fs::read(recv.join("目录").join(&long))? == b"long");
    ensure!(!recv.join("目录").join(unsupported).exists());
    ensure!(
        recv.join("目录/空目录").is_dir()
            && fs::read(recv.join("目录/a.txt"))? == fs::read(local.join("目录/a.txt"))?
    );
    let mut q = Query {
        page_size: 1,
        sort_by: Sort::Name,
        ..query()
    };
    let page = client.page(id(), q.clone()).await?;
    ensure!(page.entries[0].stat.dir && page.next_cursor.is_some());
    q.cursor = page.next_cursor;
    ensure!(client.page(id(), q.clone()).await?.entries.len() == 1);
    ensure!(client.page(id(), q).await.is_err());
    let mut t = client.submit(spec(upload, &local, &["yl-marker.bin"]))?;
    wait(|| t.progress().conflict.is_some()).await;
    t.decide(
        &t.progress().conflict.unwrap().conflict_id,
        Decision::Rename("copy.bin".into()),
        false,
    )?;
    if !direct {
        wait(|| t.progress().relay).await;
        t.allow_relay()?;
    }
    t.wait().await?;
    ensure!(fs::read(host.join("copy.bin"))? == b"marker");
    if !direct {
        let data = vec![7; 8 * 1024 * 1024];
        fs::write(local.join("compressed.txt"), &data)?;
        let mut t = client.submit(spec(upload, &local, &["compressed.txt"]))?;
        wait(|| t.progress().relay).await;
        ensure!(!host.join("compressed.txt").exists());
        let now = Instant::now();
        t.allow_relay()?;
        let p = t.wait().await?;
        eprintln!(
            "relay compressed raw={} wire={} elapsed={:?}",
            p.bytes,
            p.wire,
            now.elapsed()
        );
        ensure!(p.wire < 65536 && p.bytes == 8388608 && now.elapsed().as_secs_f64() >= 15.96875);
        ensure!(fs::read(host.join("compressed.txt"))? == data);
    } else {
        access.overwrite = true;
        state.config.lock().unwrap().file_access = access;
        for file in ["one.txt", "two.txt"] {
            fs::write(host.join(file), "prev")?;
            fs::write(local.join(file), "next")?;
        }
        for action in [Decision::Skip, Decision::Overwrite] {
            let mut t = client.submit(spec(upload, &local, &["one.txt", "two.txt"]))?;
            wait(|| t.progress().conflict.is_some()).await;
            let other = client.submit(spec(download, &recv, &["copy.bin"]))?;
            if action == Decision::Skip {
                run(other, true).await?;
            } else {
                let mut other = other;
                wait(|| other.progress().conflict.is_some()).await;
                other.cancel();
                ensure!(other.wait().await.is_err());
            }
            let c = t.progress().conflict.unwrap();
            t.decide(&c.conflict_id, action.clone(), true)?;
            let progress = timeout(Duration::from_secs(8), t.wait()).await??;
            ensure!(progress.skipped == if action == Decision::Skip { 2 } else { 0 });
            for file in ["one.txt", "two.txt"] {
                ensure!(
                    fs::read(host.join(file))?
                        == if action == Decision::Skip {
                            b"prev"
                        } else {
                            b"next"
                        }
                );
            }
        }
        fs::File::create(host.join("pause.bin"))?.set_len(5 * 1024 * 1024 + 5)?;
        let mut paused = client.submit(spec(download, &recv, &["pause.bin"]))?;
        paused.pause();
        ensure!(paused.wait().await.is_err());
        ensure!(!recv.join("pause.bin").exists());
        run(client.submit(paused.spec.clone())?, true).await?;
        ensure!(fs::metadata(recv.join("pause.bin"))?.len() == 5 * 1024 * 1024 + 5);
        state.config.lock().unwrap().file_access.send = false;
        ensure!(client.page(id(), query()).await.is_err());
        let mut denied = client.submit(spec(download, &recv, &["one.txt"]))?;
        ensure!(denied.wait().await.is_err() && !recv.join("one.txt").exists());
        state.config.lock().unwrap().file_access = access;
        let test = host.join("fault.txt");
        fs::File::create(&test)?.set_len(16 << 20)?;
        fs::write(recv.join("fault.txt"), "preserve")?;
        for short_write in [true, false] {
            let mut t = client.submit(spec(download, &recv, &["fault.txt"]))?;
            wait(|| t.progress().conflict.is_some()).await;
            if short_write {
                t.fail_at(131072);
            }
            t.decide(
                &t.progress().conflict.unwrap().conflict_id,
                Decision::Overwrite,
                false,
            )?;
            if !short_write {
                wait(|| t.progress().bytes > 0).await;
                t.cancel();
            }
            let e = timeout(Duration::from_secs(10), t.wait())
                .await?
                .unwrap_err();
            if short_write {
                ensure!(e.to_string().contains("磁盘空间不足"), "{e}");
            }
            ensure!(fs::read(recv.join("fault.txt"))? == b"preserve");
            ensure!(
                !fs::read_dir(&recv)?
                    .flatten()
                    .any(|e| e.file_name().to_string_lossy().ends_with(".part"))
            );
        }
        let large = std::env::var_os("YUANLIAN_TEST_GIB").is_some();
        if large {
            fs::create_dir_all(host.join("many/sub"))?;
            fs::write(host.join("many/sub/match"), "nested")?;
            for i in 0..9999 {
                fs::File::create(host.join(format!("many/x{i:05}")))?;
            }
            let mut q = query();
            q.location.components.push("many".into());
            let found = client
                .page(
                    id(),
                    Query {
                        name_filter: "X09998".into(),
                        ..q.clone()
                    },
                )
                .await?;
            ensure!(found.entries.len() == 1 && found.entries[0].name == "x09998");
            ensure!(
                client
                    .page(
                        id(),
                        Query {
                            name_filter: "match".into(),
                            ..q.clone()
                        }
                    )
                    .await?
                    .entries
                    .is_empty()
            );
            let mut all = std::collections::HashSet::new();
            loop {
                let page = client.page(id(), q.clone()).await?;
                ensure!(page.entries.len() <= 200);
                for e in page.entries {
                    ensure!(all.insert(e.name));
                }
                q.cursor = page.next_cursor;
                if q.cursor.is_none() {
                    break;
                }
            }
            ensure!(all.len() == 10000);
            eprintln!("unique entries={}", all.len());
        }
        let size = if large { 1u64 << 30 } else { 12 << 20 };
        let offset = if large { 384u64 << 20 } else { 4 << 20 };
        let source = host.join("resume.bin");
        fs::File::create(&source)?.set_len(size)?;
        let mut first = client.submit(spec(download, &recv, &["resume.bin"]))?;
        first.interrupt_at(offset);
        let retry = first.spec.clone();
        ensure!(first.wait().await.is_err());
        ensure!(!recv.join("resume.bin").exists());
        return Ok(Some((retry, size, offset)));
    }
    Ok(None)
}
pub(crate) async fn resume(
    viewer: &control::State,
    (mut retry, size, offset): (Batch, u64, u64),
) -> Result<()> {
    let client = viewer.lock().unwrap().file_backend.clone().unwrap();
    wait(|| client.direct() == Some(true)).await;
    let roots = client.list(Location::default()).await?;
    ensure!(roots.len() == 1 && roots[0].root_id != retry.remote.root_id);
    retry.remote.root_id = roots[0].root_id.clone();
    let recv = retry.local.clone();
    let mut next = client.submit(retry)?;
    let p = next.wait().await?;
    eprintln!(
        "resume size={size} durable={offset} first={:?} new={}",
        p.first_block, p.bytes
    );
    ensure!(
        p.first_block == Some(offset / 131072) && p.resumed == offset && p.bytes == size - offset
    );
    ensure!(fs::metadata(recv.join("resume.bin"))?.len() == size);
    Ok(())
}
