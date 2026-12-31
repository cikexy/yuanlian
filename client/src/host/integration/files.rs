use super::*;
pub(super) mod backend;
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires local Node relay and synthetic viewer"]
async fn ui_loopback() -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(150), file_fixture(true, true, true)).await?
}
use crate::fs_transfer::{Client, Direction, Location};
use std::{fs, path::Path};
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Node and local relay dependencies"]
async fn single() -> anyhow::Result<()> {
    run_session(true).await
}
async fn consent(client: &Client, direct: bool) {
    if !direct {
        wait(|| client.waiting().is_some()).await;
        let key = client.waiting().unwrap();
        assert!(client.allow_relay("not-this-job").is_err());
        client.allow_relay(&key).unwrap();
    }
}
pub(super) async fn exercise(
    dir: &Path,
    state: &Arc<HostState>,
    viewer: &Arc<Mutex<control::Shared>>,
    direct: bool,
) -> anyhow::Result<()> {
    let key = format!("{} · 987654321", state.config_snapshot().server);
    let fp = state.history.pins()[&key].clone();
    let host = dir.join("已授权");
    let local = dir.join("本地");
    fs::create_dir_all(&host)?;
    fs::create_dir_all(&local)?;
    let client = viewer.lock().unwrap().file_backend.clone().unwrap();
    wait(|| client.direct() == Some(direct)).await;
    assert!(client.list(Location::default()).await?.is_empty());
    state
        .history
        .set_folders(&key, &fp, vec![crate::transfer::approved_root(&host)?])?;
    let roots = client.list(Location::default()).await?;
    assert_eq!(roots.len(), 1);
    let path = |name: &str| Location {
        root_id: roots[0].root_id.clone(),
        components: if name.is_empty() {
            vec![]
        } else {
            vec![name.to_string()]
        },
    };
    assert!(client.list(path("..")).await.is_err());
    let marker = "yl-marker.bin";
    let src = local.join("src.bin");
    let dst = local.join("out.bin");
    let bytes = b"yl-synthetic-file-body".repeat(if direct { 200000 } else { 30000 });
    fs::write(&src, &bytes)?;
    if !direct {
        let transfer = client.transfer(Direction::Upload, src.clone(), path(marker));
        let cancel = async {
            wait(|| client.waiting().is_some()).await;
            tokio::time::sleep(Duration::from_millis(120)).await;
            assert_eq!(fs::read_dir(&host).unwrap().count(), 0);
            client.cancel().unwrap();
        };
        let (r, _) = tokio::join!(transfer, cancel);
        assert!(r.is_err());
        wait(|| fs::read_dir(&host).unwrap().count() == 0).await;
    }
    for direction in [Direction::Upload, Direction::Download] {
        let start = Instant::now();
        let transfer = client.transfer(
            direction,
            if direction == Direction::Upload {
                src.clone()
            } else {
                dst.clone()
            },
            path(marker),
        );
        let (r, _) = tokio::join!(transfer, consent(&client, direct));
        r?;
        let elapsed = start.elapsed();
        eprintln!(
            "direct={direct} {direction:?} bytes={} elapsed={elapsed:?}",
            bytes.len()
        );
        if !direct {
            assert!(elapsed.as_secs_f64() >= (bytes.len() - 16384) as f64 / 524288.0);
        }
        assert_eq!(fs::read(host.join(marker))?, bytes);
        let list = client.list(path("")).await?;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, marker);
        assert_eq!(list[0].size, bytes.len() as u64);
    }
    assert_eq!(fs::read(&dst)?, bytes);
    assert!(
        client
            .transfer(Direction::Upload, src.clone(), path(marker))
            .await
            .is_err()
    );
    assert_eq!(fs::read(host.join(marker))?, bytes);
    if direct {
        for n in [0, 1, 131071, 131072, 131073] {
            let name = format!("boundary-{n}");
            fs::write(&src, vec![21; n])?;
            client
                .transfer(Direction::Upload, src.clone(), path(&name))
                .await?;
            assert_eq!(fs::read(host.join(&name))?, vec![21; n]);
            fs::remove_file(host.join(&name))?;
        }
        client.reset_stream();
        wait(|| client.direct() != Some(true)).await;
        assert!(viewer.lock().unwrap().link.as_ref().unwrap().live());
        wait(|| client.direct() == Some(true)).await;
        assert_eq!(client.list(path("")).await?.len(), 1);
    } else {
        let transfer = client.transfer(Direction::Upload, src, path("cancel.bin"));
        let interrupt = async {
            consent(&client, false).await;
            wait(|| fs::read_dir(&host).unwrap().count() > 1).await;
            tokio::time::sleep(Duration::from_millis(90)).await;
            client.cancel().unwrap();
        };
        assert!(tokio::join!(transfer, interrupt).0.is_err());
        wait(|| fs::read_dir(&host).unwrap().count() == 1).await;
        let transfer =
            client.transfer(Direction::Download, local.join("revoked.bin"), path(marker));
        let revoke = async {
            consent(&client, false).await;
            wait(|| fs::read_dir(&local).unwrap().count() > 2).await;
            state.history.set_folders(&key, &fp, vec![]).unwrap();
        };
        assert!(tokio::join!(transfer, revoke).0.is_err());
        assert_eq!(fs::read_dir(&local)?.count(), 2);
    }
    state.history.set_folders(&key, &fp, vec![])?;
    assert!(client.list(path("")).await.is_err());
    Ok(())
}
