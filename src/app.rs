use crate::config::{Config, Paths};
use crate::registry::Registry;
use anyhow::Result;

/// Everything a command needs: paths, config, and the loaded registry.
pub struct Ctx {
    pub paths: Paths,
    pub config: Config,
    pub reg: Registry,
    pub json: bool,
}

impl Ctx {
    pub fn load(json: bool) -> Result<Self> {
        let paths = Paths::resolve()?;
        let config = Config::load(&paths.config_file)?;
        let reg = Registry::load(&paths.registry(), &config.device(&paths.data))?;
        Ok(Ctx {
            paths,
            config,
            reg,
            json,
        })
    }
}
