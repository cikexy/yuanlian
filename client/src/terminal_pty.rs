//! Only an interactive local user can create a shell. No network-supplied
//! command line, environment, working directory or PID enters this adapter.
use anyhow::{Context, Result, ensure};
use std::{fs::File, path::PathBuf};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Process, identity, spawn};
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{Process, identity, spawn};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub rows: u16,
    pub cols: u16,
}
impl Size {
    pub fn new(rows: u16, cols: u16) -> Result<Self> {
        ensure!(
            (2..=300).contains(&rows)
                && (2..=500).contains(&cols)
                && u32::from(rows) * u32::from(cols) <= 120000,
            "终端尺寸无效"
        );
        Ok(Self { rows, cols })
    }
    pub fn temporary(self) -> Self {
        Self {
            cols: if self.cols > 2 { self.cols - 1 } else { 3 },
            ..self
        }
    }
}
pub struct Pty {
    pub reader: File,
    pub writer: File,
    pub process: Process,
    pub shell: String,
    pub login: String,
}
#[cfg(test)]
mod tests;
