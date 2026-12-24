//! Command line. Hand-parsed: the surface is five commands.

use std::path::PathBuf;

use crate::state::secret;
use crate::util::hex;

pub const USAGE: &str = "\
forge-gateway: capability links, git and API front, bundles and MCP tools for a private Forgejo

USAGE:
  forge-gateway serve --config FILE     run the gateway
  forge-gateway check --config FILE     validate a config file and exit
  forge-gateway gen-secret              print a new agent secret and its hash
  forge-gateway hash-secret             read a secret on stdin, print its hash
  forge-gateway version
";

pub enum Command {
    Serve { config: PathBuf },
    Check { config: PathBuf },
    GenSecret,
    HashSecret,
    Version,
}

pub fn parse(args: &[String]) -> Result<Command, String> {
    let mut iter = args.iter();
    let command = iter.next().ok_or("no command given")?;
    let mut config = None;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--config" | "-c" => config = Some(PathBuf::from(iter.next().ok_or("--config needs a path")?)),
            other => return Err(format!("unexpected argument '{other}'")),
        }
    }
    let need_config = || config.clone().ok_or_else(|| "--config FILE is required".to_string());
    Ok(match command.as_str() {
        "serve" => Command::Serve { config: need_config()? },
        "check" => Command::Check { config: need_config()? },
        "gen-secret" => Command::GenSecret,
        "hash-secret" => Command::HashSecret,
        "version" | "--version" | "-V" => Command::Version,
        other => return Err(format!("unknown command '{other}'")),
    })
}

/// A new agent secret and the hash to put in the config.
pub fn gen_secret() -> (String, String) {
    let value = secret::new_agent_secret();
    let hash = hex(&secret::hash(&value));
    (value, hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses() {
        assert!(matches!(parse(&args(&["serve", "--config", "x.json"])), Ok(Command::Serve { .. })));
        assert!(parse(&args(&["serve"])).is_err());
        assert!(parse(&args(&["bogus"])).is_err());
        assert!(matches!(parse(&args(&["gen-secret"])), Ok(Command::GenSecret)));
        let (value, hash) = gen_secret();
        assert!(value.starts_with("fga_") && hash.len() == 64);
    }
}
