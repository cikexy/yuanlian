//! Independent of the device login. A probe never sends a password or opens a controller.
use anyhow::{Result, ensure};
use futures_util::{SinkExt, StreamExt, stream::FuturesUnordered};
use serde::{Deserialize, Serialize};
use tokio::time::{Duration, Instant, timeout, timeout_at};
use tokio_tungstenite::{connect_async_with_config, tungstenite::Message};

pub const MAX_BACKUPS: usize = 4;

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Routes {
    pub backups: Vec<String>,
    /// Index into primary + backups. None selects automatically.
    pub fixed: Option<usize>,
}

impl Routes {
    pub fn normalize(&mut self, primary: &str) -> Result<()> {
        ensure!(self.backups.len() <= MAX_BACKUPS, "最多添加 4 台备用中继");
        ensure!(
            self.fixed.is_none_or(|i| i <= self.backups.len()),
            "指定的中继不存在"
        );
        let mut seen = std::collections::HashSet::new();
        for address in std::iter::once(primary.to_owned()).chain(self.backups.iter().cloned()) {
            let base = crate::host_config::normalize_server(&address)?;
            ensure!(
                !base.contains(['@', '?', '#', '\\']) && base.len() <= 512,
                "请填写不含凭据、查询参数或片段的中继地址"
            );
            let uri = base.parse::<tokio_tungstenite::tungstenite::http::Uri>()?;
            ensure!(uri.host().is_some_and(|h| !h.is_empty()), "缺少中继主机名");
            ensure!(seen.insert(base.clone()), "中继地址重复");
        }
        for address in &mut self.backups {
            *address = crate::host_config::normalize_server(address)?;
        }
        Ok(())
    }

    pub fn nodes(&self, primary: &str) -> Vec<String> {
        std::iter::once(primary.to_owned())
            .chain(self.backups.iter().cloned())
            .collect()
    }
    pub fn auto(&self) -> bool {
        !self.backups.is_empty() && self.fixed.is_none()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Sample {
    pub node: usize,
    pub ms: u32,
    pub jitter: u32,
    pub missed: u32,
    pub transfer_ms: u32,
    queued: u64,
}

impl Sample {
    // All terms in approximate milliseconds; penalize stalls and existing backpressure.
    pub fn score(&self) -> u32 {
        self.ms
            + self.jitter * 2
            + self.missed * 250
            + self.transfer_ms.min(250)
            + (self.queued / 4096).min(500) as u32
    }
    pub fn label(&self) -> String {
        format!(
            "{} ms · 抖动 {} ms · 超时 {}/3",
            self.ms, self.jitter, self.missed
        )
    }
}

async fn measure(node: usize, base: String, id: Option<&str>) -> Result<Sample> {
    let url = match id {
        Some(id) => format!("{base}/ws/probe?id={id}"),
        None => format!("{base}/ws/probe"),
    };
    let (mut ws, _) = connect_async_with_config(url, None, true).await?;
    let mut result = Sample {
        node,
        ..Default::default()
    };
    let mut times = Vec::new();
    for index in 0..4 {
        let start = Instant::now();
        ws.send(Message::text("?")).await?;
        let Ok(message) = timeout(Duration::from_millis(650), ws.next()).await else {
            if index == 3 {
                result.transfer_ms = 650;
            } else {
                result.missed += 1;
            }
            continue;
        };
        let msg = message.ok_or_else(|| anyhow::anyhow!("中继未响应"))??;
        let ms = start.elapsed().as_millis().min(5000) as u32;
        if index == 3 {
            ensure!(matches!(msg,Message::Binary(ref bytes) if bytes.len()==16384));
            result.transfer_ms = ms;
        } else {
            let value: serde_json::Value = serde_json::from_str(msg.to_text()?)?;
            ensure!(value["type"] == "sample");
            result.queued = result.queued.max(value["queued"].as_u64().unwrap_or(0));
            times.push(ms);
        }
    }
    ensure!(!times.is_empty());
    times.sort_unstable();
    result.ms = times[times.len() / 2];
    result.jitter = times[times.len() - 1] - times[0];
    result.transfer_ms = result.transfer_ms.saturating_sub(result.ms);
    Ok(result)
}

/// Bound initial delay when one of the configured servers is unreachable.
pub async fn race(nodes: &[String], id: Option<&str>, fast: bool) -> Vec<Sample> {
    let mut pending = FuturesUnordered::new();
    for (i, node) in nodes.iter().enumerate() {
        pending.push(measure(i, node.clone(), id));
    }
    let mut deadline = Instant::now() + Duration::from_secs(3);
    let mut samples = vec![];
    while let Ok(Some(outcome)) = timeout_at(deadline, pending.next()).await {
        if let Ok(sample) = outcome {
            if fast && samples.is_empty() {
                deadline = deadline.min(Instant::now() + Duration::from_millis(100));
            }
            samples.push(sample);
        }
    }
    samples.sort_by_key(|s| (s.score(), s.node));
    samples
}

#[derive(Default)]
pub struct Monitor {
    candidate: Option<usize>,
    streak: u8,
}

impl Monitor {
    // Demand three consecutive wins. A tiny difference doesn't justify reauthentication.
    pub fn better(&mut self, active: usize, samples: &[Sample]) -> Option<usize> {
        let winner = samples
            .first()
            .filter(|s| {
                s.node != active
                    && samples.iter().find(|a| a.node == active).is_some_and(|a| {
                        a.score() > s.score() + 40 && a.score() * 3 > s.score() * 4
                    })
            })
            .map(|s| s.node);
        if self.candidate != winner {
            self.candidate = winner;
            self.streak = 0;
        }
        self.streak = self.streak.saturating_add(1);
        winner.filter(|_| self.streak >= 3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn routes_validate_and_normalize() {
        let mut routes = Routes {
            backups: vec!["https://b/".into()],
            fixed: Some(1),
        };
        routes.normalize("ws://a").unwrap();
        assert_eq!(routes.backups[0], "wss://b");
        assert!(routes.normalize("wss://b").is_err());
        routes.fixed = Some(2);
        assert!(routes.normalize("ws://a").is_err());
    }
    #[test]
    fn do_not_flap_or_switch_for_a_single_fast_sample() {
        let mut monitor = Monitor::default();
        let mut samples = [
            Sample {
                node: 1,
                ms: 20,
                ..Default::default()
            },
            Sample {
                node: 0,
                ms: 80,
                ..Default::default()
            },
        ];
        assert_eq!(monitor.better(0, &samples), None);
        samples[0].missed = 1;
        assert_eq!(monitor.better(0, &samples), None);
        samples[0].missed = 0;
        for expected in [None, None, Some(1)] {
            assert_eq!(monitor.better(0, &samples), expected);
        }
        assert_eq!(monitor.better(0, &samples[..1]), None);
    }
}
