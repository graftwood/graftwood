//! What every command needs: where it is running, and the settings in force.

use std::collections::HashMap;
use std::path::PathBuf;

use graftwood_client::Client;
use graftwood_client::cache::DiskCache;
use graftwood_client::config::{ClientConfig, FileConfig};
use graftwood_client::workcopy::WorkingCopy;

use crate::report::{CliError, ErrorKind};

pub struct Ctx {
    pub dir: PathBuf,
    pub flags: FileConfig,
    pub env: HashMap<String, String>,
}

impl Ctx {
    pub fn working_copy(&self) -> Result<WorkingCopy, CliError> {
        WorkingCopy::discover(&self.dir).map_err(|_| {
            CliError::new(
                ErrorKind::WorkingCopy,
                format!("{} is not inside a working copy", self.dir.display()),
            )
            .next("run `gw checkout <rev> <dir>` to create one, or cd into one")
        })
    }

    /// The settings, with the working copy's own configuration if there is one.
    pub fn config(&self, wc: Option<&WorkingCopy>) -> Result<ClientConfig, CliError> {
        Ok(ClientConfig::resolve(
            wc.map(WorkingCopy::root),
            &self.env,
            self.flags.clone(),
        )?)
    }

    pub fn connect(&self, config: &ClientConfig) -> Result<Client, CliError> {
        Ok(config.connect()?)
    }

    /// Object reads through the daemon and cache if there are any, then the server.
    pub fn reader(
        &self,
        config: &ClientConfig,
    ) -> Result<graftwood_client::tiers::Fallback<Client>, CliError> {
        Ok(config.reader()?)
    }

    pub fn cache(&self, config: &ClientConfig) -> Result<DiskCache, CliError> {
        std::fs::create_dir_all(&config.cache_dir)?;
        Ok(DiskCache::open(&config.cache_dir, config.cache_max_bytes)?)
    }
}
