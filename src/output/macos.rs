//! macOS paste: arboard for the pasteboard + synthetic Cmd+V CGEvents (needs the
//! Accessibility permission). Not implemented yet; this stub keeps the crate compiling.

use anyhow::{Result, bail};

use super::Paster;
use crate::config::OutputConfig;

pub struct MacPaster;

impl MacPaster {
    pub fn new(_cfg: &OutputConfig) -> Result<Self> {
        Ok(Self)
    }
}

impl Paster for MacPaster {
    fn insert(&mut self, _text: &str) -> Result<()> {
        bail!("pasting is not implemented on macOS yet")
    }

    fn reconfigure(&mut self, _cfg: &OutputConfig) -> Result<()> {
        Ok(())
    }
}
