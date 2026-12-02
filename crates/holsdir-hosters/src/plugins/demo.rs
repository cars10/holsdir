//! Screenshot/benchmark stand-in for the real hosters (cargo feature `demo`, never in releases).
//! Claims a hoster's domain and serves its links from a local file server, so the UI shows real
//! downloads under the real hoster's name.
//!
//! `HOLSDIR_DEMO_DIR/links.tsv` maps each link to a file: `<url>\t<path>`, with `<path>`
//! relative to `HOLSDIR_DEMO_DIR` (read for name and size) and to `HOLSDIR_DEMO_URL` (where the
//! download comes from). Links that aren't listed or whose file is missing are offline.

use std::path::PathBuf;

use async_trait::async_trait;

use crate::{
    AccountInfo, Credentials, Ctx, DirectLink, FileInfo, HostError, HostResult, Hoster, Limits,
    ServiceInfo,
};

pub struct Demo {
    pub id: &'static str,
    pub name: &'static str,
    pub domain: &'static str,
}

fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_default()
}

impl Demo {
    fn lookup(&self, url: &str) -> Option<(String, u64)> {
        find(&PathBuf::from(env("HOLSDIR_DEMO_DIR")), url)
    }
}

/// The link's file: path below `dir` and size.
fn find(dir: &std::path::Path, url: &str) -> Option<(String, u64)> {
    let links = std::fs::read_to_string(dir.join("links.tsv")).ok()?;
    let path = links
        .lines()
        .find_map(|l| l.split_once('\t').filter(|(u, _)| *u == url))?
        .1
        .trim()
        .to_string();
    let size = std::fs::metadata(dir.join(&path)).ok()?.len();
    Some((path, size))
}

fn base_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

#[async_trait]
impl Hoster for Demo {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: self.id,
            name: self.name,
            site: None,
            login_label: None,
            secret_label: "",
            secret_help: None,
            supports_free: true,
        }
    }

    fn matches(&self, url: &str) -> bool {
        crate::domain_of(url).as_deref() == Some(self.domain)
    }

    fn limits(&self, _premium: bool) -> Limits {
        Limits {
            max_parallel: 0,
            max_conns: 4,
        }
    }

    async fn check(&self, _ctx: &Ctx, urls: &[String]) -> Vec<HostResult<FileInfo>> {
        urls.iter()
            .map(|u| match self.lookup(u) {
                Some((path, size)) => Ok(FileInfo {
                    name: Some(base_name(&path)),
                    size: Some(size),
                    online: Some(true),
                    md5: None,
                }),
                None => Err(HostError::Offline),
            })
            .collect()
    }

    async fn account_info(&self, _ctx: &Ctx, _creds: &Credentials) -> HostResult<AccountInfo> {
        Ok(AccountInfo {
            premium: true,
            expires_at: None,
            traffic_left: None,
        })
    }

    async fn resolve(
        &self,
        _ctx: &Ctx,
        url: &str,
        _c: Option<&Credentials>,
        _p: Option<&str>,
    ) -> HostResult<DirectLink> {
        let (path, size) = self.lookup(url).ok_or(HostError::Offline)?;
        let mut link = DirectLink::new(format!("{}/{path}", env("HOLSDIR_DEMO_URL")), 4);
        link.name = Some(base_name(&path));
        link.size = Some(size);
        Ok(link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_listed_files() {
        let dir = std::env::temp_dir().join(format!("holsdir-demo-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/a.rar"), b"12345").unwrap();
        std::fs::write(
            dir.join("links.tsv"),
            "https://ddownload.com/x/a.rar\tsub/a.rar\nhttps://1fichier.com/?gone\tsub/gone.rar\n",
        )
        .unwrap();
        let hit = find(&dir, "https://ddownload.com/x/a.rar");
        let gone = find(&dir, "https://1fichier.com/?gone");
        let unlisted = find(&dir, "https://ddownload.com/y/b.rar");
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(hit, Some(("sub/a.rar".into(), 5)));
        assert_eq!(base_name("sub/a.rar"), "a.rar");
        assert_eq!(gone, None);
        assert_eq!(unlisted, None);
    }
}
