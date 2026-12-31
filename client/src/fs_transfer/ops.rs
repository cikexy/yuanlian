use super::*;
use std::{collections::HashMap, path::Path};
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub op_id: String,
    pub parent: Location,
    pub action: Action,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields, tag = "op", rename_all = "snake_case")]
pub enum Action {
    Mkdir {
        new_name: String,
    },
    Rename {
        target: String,
        new_name: String,
        expected_revision: String,
    },
    Delete {
        target: String,
        recursive: bool,
        confirm_token: Option<String>,
    },
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct OpResult {
    pub affected: usize,
    pub count: usize,
    pub bytes: u64,
    pub revision: String,
    pub confirm_token: Option<String>,
    pub partial: bool,
}
#[derive(Default)]
pub(super) struct Operations {
    previews: HashMap<String, (Instant, String)>,
    cache: HashMap<String, (String, OpResult)>,
}
struct Node {
    parts: Vec<String>,
    name: String,
    stat: storage::Stat,
    identity: String,
}
fn scan(
    root: &Path,
    parts: &mut Vec<String>,
    n: &str,
    nodes: &mut Vec<Node>,
    budget: &mut usize,
    hidden: bool,
    allowed: &impl Fn() -> bool,
) -> Result<()> {
    ensure!(allowed() && parts.len() < 64, "DENIED");
    let parent = Directory::open(root, parts)?;
    let st = parent.stat(n)?.context("CONFIRM_REQUIRED")?;
    ensure!(hidden || !st.hidden, "DENIED");
    *budget += 256 + n.len() + parts.iter().map(|s| s.len() + 24).sum::<usize>();
    ensure!(
        *budget < 32 * 1024 * 1024 && nodes.len() < 100000,
        "DIR_LIMIT"
    );
    let mut identity = String::new();
    if st.dir {
        parts.push(n.into());
        let d = Directory::open(root, parts)?;
        identity = d.stable()?;
        let mut children = vec![];
        d.names(|child| {
            ensure!(allowed(), "DENIED");
            ensure!(storage::name(&child), "PATH_INVALID");
            children.push(child);
            Ok(())
        })?;
        children.sort();
        for child in children {
            scan(root, parts, &child, nodes, budget, hidden, allowed)?;
        }
        parts.pop();
    }
    nodes.push(Node {
        parts: parts.clone(),
        name: n.into(),
        stat: st,
        identity,
    });
    Ok(())
}
impl Operations {
    pub(super) fn apply(
        &mut self,
        root: &Path,
        op: Operation,
        hidden: bool,
        allowed: impl Fn() -> bool,
    ) -> Result<OpResult> {
        ensure!(valid_id(&op.op_id) && allowed(), "DENIED");
        let dir = Directory::open(root, &op.parent.components)?;
        if !hidden {
            let (existing, new) = match &op.action {
                Action::Mkdir { new_name } => (None, Some(new_name)),
                Action::Rename {
                    target, new_name, ..
                } => (Some(target), Some(new_name)),
                Action::Delete { target, .. } => (Some(target), None),
            };
            if let Some(n) = new {
                ensure!(!n.starts_with('.'), "DENIED");
            }
            if let Some(n) = existing {
                ensure!(
                    !n.starts_with('.') && !dir.stat(n)?.is_some_and(|s| s.hidden),
                    "DENIED"
                );
            }
        }
        let key = hash(&serde_json::to_vec(&(dir.stable()?, &op))?);
        if let Some((k, r)) = self.cache.get(&op.op_id) {
            ensure!(*k == key, "PATH_INVALID");
            return Ok(r.clone());
        }
        let mut result = OpResult::default();
        match &op.action {
            Action::Mkdir { new_name } => {
                dir.mkdir(new_name)?;
                result.affected = 1;
            }
            Action::Rename {
                target,
                new_name,
                expected_revision,
            } => {
                dir.change(target, expected_revision, Some(new_name))?;
                result.affected = 1;
            }
            Action::Delete {
                target,
                recursive,
                confirm_token,
            } => {
                let ticket = if let Some(token) = confirm_token {
                    Some(self.previews.remove(token).context("CONFIRM_REQUIRED")?)
                } else {
                    None
                };
                let mut tree = vec![];
                scan(
                    root,
                    &mut op.parent.components.clone(),
                    target,
                    &mut tree,
                    &mut 0,
                    hidden,
                    &allowed,
                )?;
                ensure!(*recursive || tree.len() == 1, "CONFIRM_REQUIRED");
                let mut fingerprint = sha2::Sha256::default();
                use sha2::Digest;
                fingerprint.update(serde_json::to_vec(&(
                    dir.stable()?,
                    &op.parent,
                    target,
                    recursive,
                ))?);
                for node in &tree {
                    fingerprint.update(serde_json::to_vec(&(
                        &node.parts,
                        &node.name,
                        &node.stat,
                        &node.identity,
                    ))?);
                    result.bytes = result
                        .bytes
                        .checked_add(node.stat.size)
                        .context("DIR_LIMIT")?;
                }
                result.count = tree.len();
                let signature = data_encoding::HEXLOWER.encode(&fingerprint.finalize());
                if let Some((when, saved)) = ticket {
                    ensure!(
                        when.elapsed() < Duration::from_secs(60) && signature == saved,
                        "CONFIRM_REQUIRED"
                    );
                    for node in tree {
                        let change = || -> Result<()> {
                            ensure!(allowed(), "DENIED");
                            let parent = Directory::open(root, &node.parts)?;
                            let revision = if node.stat.dir {
                                let mut parts = node.parts;
                                parts.push(node.name.clone());
                                let d = Directory::open(root, &parts)?;
                                ensure!(d.stable()? == node.identity, "CONFIRM_REQUIRED");
                                d.names(|_| anyhow::bail!("CONFIRM_REQUIRED"))?;
                                parent
                                    .stat(&node.name)?
                                    .context("CONFIRM_REQUIRED")?
                                    .revision
                            } else {
                                node.stat.revision
                            };
                            parent.change(&node.name, &revision, None)
                        };
                        if let Err(err) = change() {
                            if result.affected == 0 {
                                return Err(err);
                            }
                            result.partial = true;
                            break;
                        }
                        result.affected += 1;
                    }
                } else {
                    self.previews
                        .retain(|_, (t, _)| t.elapsed() < Duration::from_secs(60));
                    ensure!(self.previews.len() < 32, "RATE_LIMITED");
                    let token = id();
                    self.previews
                        .insert(token.clone(), (Instant::now(), signature));
                    result.confirm_token = Some(token);
                }
            }
        }
        result.revision = dir.revision()?;
        if self.cache.len() >= 256 {
            self.cache.clear()
        }
        self.cache.insert(op.op_id, (key, result.clone()));
        Ok(result)
    }
}
