use anyhow::Result;

use crate::config::Name;
use crate::remote::Remote;

const DOCKERFILE: &str = include_str!("server/proxy/Dockerfile");

const UPDATE: &str = concat!(
    include_str!("server/common.sh"),
    include_str!("server/proxy.sh"),
    include_str!("server/update-proxy.sh")
);

pub fn image() -> &'static str {
    DOCKERFILE.trim_start_matches("FROM ").trim_end()
}

pub fn is_behind(running: &str) -> bool {
    match (version(running), version(image())) {
        (Some(running), Some(current)) => running < current,
        _ => false,
    }
}

pub fn update(remote: &Remote, app: &Name, running: &str) -> Result<()> {
    if !is_behind(running) {
        return Ok(());
    }
    remote.run(
        UPDATE,
        &[app.as_str(), image()],
        "",
        &format!("{app} is live, but the server's proxy is still the old version. Fix the problem above and run goshen deploy again."),
    )
}

fn version(image: &str) -> Option<Vec<u32>> {
    image
        .strip_prefix("caddy:")?
        .strip_suffix("-alpine")?
        .split('.')
        .map(|part| part.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_older_proxy_is_behind() {
        assert!(version(image()).is_some(), "{}", image());
        assert!(is_behind("caddy:2.9.10-alpine"));
        for running in [image(), "caddy:99.0.0-alpine", "caddy:latest", ""] {
            assert!(!is_behind(running), "{running}");
        }
    }
}
