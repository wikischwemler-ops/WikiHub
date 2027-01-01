//! What there is: every repository of the owner whose newest release has a setup. Nothing about
//! single programs is written down here, so a new one appears by itself.
//!
//! Private repositories need a sign-in. WikiHub takes the one of the GitHub CLI (`gh`) at the
//! moment of asking; it is never saved, shown or sent anywhere but to api.github.com.
use crate::version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

pub const OWNER: &str = "wikischwemler-ops";
const GITHUB: &str = "https://api.github.com";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    /// Name of the program, as the setup registers it in Windows.
    pub name: String,
    pub repo: String,
    pub about: String,
    pub private: bool,
    pub version: String,
    /// Day of the release, "2027-01-01".
    pub date: String,
    pub notes: String,
    pub page: String,
    pub setup: Setup,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub file: String,
    /// Address of the asset in the interface of GitHub; works for private repositories too.
    pub url: String,
    pub size: u64,
    /// SHA-256 as GitHub lists it, lowercase.
    pub sha256: String,
}

/// Where to ask, and with which sign-in.
#[derive(Clone)]
pub struct Source {
    base: String,
    token: Option<String>,
}

impl Source {
    pub fn github() -> Source {
        // Another address is for tests only and never gets the sign-in.
        match std::env::var("WIKIHUB_API") {
            Ok(base) if base.starts_with("http://127.0.0.1:") => Source { base, token: None },
            _ => Source { base: GITHUB.into(), token: gh_token() },
        }
    }

    pub fn signed_in(&self) -> bool {
        self.token.is_some()
    }

    fn request(&self, url: &str, accept: &str, from: u64) -> Result<ureq::Response, Error> {
        // Only addresses of the same server, so the sign-in cannot go elsewhere.
        if !url.starts_with(&format!("{}/", self.base)) {
            return Err(Error::Other(format!("unexpected address: {url}")));
        }
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(60))
            .try_proxy_from_env(true)
            // A redirect leads to the file store, which must not see the sign-in.
            .redirect_auth_headers(ureq::RedirectAuthHeaders::Never)
            .build();
        let mut r = agent.get(url).set("User-Agent", concat!("WikiHub/", env!("CARGO_PKG_VERSION"))).set("Accept", accept);
        if let Some(t) = &self.token {
            r = r.set("Authorization", &format!("Bearer {t}"));
        }
        if from > 0 {
            r = r.set("Range", &format!("bytes={from}-"));
        }
        r.call().map_err(|e| match e {
            ureq::Error::Status(404, _) => Error::Missing,
            ureq::Error::Status(401, _) => Error::SignIn,
            ureq::Error::Status(403 | 429, _) => Error::Limit,
            ureq::Error::Status(code, _) => Error::Other(format!("GitHub: {code}")),
            ureq::Error::Transport(_) => Error::Offline,
        })
    }

    fn json(&self, path: &str) -> Result<Value, Error> {
        let url = format!("{}{path}", self.base);
        let ask = || self.request(&url, "application/vnd.github+json", 0);
        // A short gap in the connection is no reason to come back with nothing.
        let r = ask().or_else(|e| if e == Error::Offline { std::thread::sleep(Duration::from_secs(2)); ask() } else { Err(e) })?;
        r.into_json().map_err(|e| Error::Other(e.to_string()))
    }

    /// The bytes of a setup from this one on, and with which one they really begin.
    pub fn open(&self, setup: &Setup, from: u64) -> Result<(Box<dyn std::io::Read + Send + Sync>, u64), Error> {
        let r = self.request(&setup.url, "application/octet-stream", from)?;
        let from = if r.status() == 206 { from } else { 0 };
        Ok((r.into_reader(), from))
    }

    #[cfg(test)]
    pub fn local(base: String) -> Source {
        Source { base, token: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    Offline,
    Limit,
    SignIn,
    Missing,
    Other(String),
}

/// The sign-in of the GitHub CLI, if it is there.
fn gh_token() -> Option<String> {
    let fixed = std::env::var("ProgramFiles").map(|p| format!("{p}\\GitHub CLI\\gh.exe")).unwrap_or_default();
    ["gh.exe", &fixed].iter().filter(|p| !p.is_empty()).find_map(|exe| {
        let mut c = std::process::Command::new(exe);
        c.args(["auth", "token", "--hostname", "github.com"]);
        crate::quiet(&mut c);
        let out = c.output().ok().filter(|o| o.status.success())?;
        let t = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (!t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic())).then_some(t)
    })
}

/// All programs, by name. Asks for eight releases at a time.
pub fn load(source: &Source) -> Result<Vec<Tool>, Error> {
    let mut repos = Vec::new();
    for page in 1..=10 {
        let path = if source.signed_in() {
            format!("/user/repos?per_page=100&page={page}")
        } else {
            format!("/users/{OWNER}/repos?per_page=100&page={page}")
        };
        let list = source.json(&path)?;
        let list = list.as_array().cloned().unwrap_or_default();
        let full = list.len() == 100;
        repos.extend(list.into_iter().filter(wanted));
        if !full {
            break;
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found = std::sync::Mutex::new(Vec::new());
    let failed = std::sync::Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(repo) = repos.get(i) else { break };
                let name = repo["name"].as_str().unwrap_or_default();
                match source.json(&format!("/repos/{OWNER}/{name}/releases/latest")) {
                    Ok(release) => found.lock().unwrap().extend(tool(repo, &release)),
                    Err(Error::Missing) => {}
                    Err(e) => *failed.lock().unwrap() = Some(e),
                }
            });
        }
    });
    // Half a list would look as if programs had vanished.
    if let Some(e) = failed.into_inner().unwrap() {
        return Err(e);
    }
    Ok(newest(found.into_inner().unwrap()))
}

/// One entry for each program, by name. An archive or a second repository can offer the same
/// program: the newest version counts, then the repository that is named like the program.
fn newest(all: Vec<Tool>) -> Vec<Tool> {
    let mut out: Vec<Tool> = Vec::new();
    for t in all {
        let own = |t: &Tool| version::key(&t.repo) == version::key(&t.name);
        match out.iter_mut().find(|o| version::key(&o.name) == version::key(&t.name)) {
            Some(o) if newer(&t.version, &o.version) || (!newer(&o.version, &t.version) && own(&t) && !own(o)) => *o = t,
            Some(_) => {}
            None => out.push(t),
        }
    }
    out.sort_by_key(|t| t.name.to_lowercase());
    out
}

fn wanted(repo: &Value) -> bool {
    repo["owner"]["login"].as_str().is_some_and(|o| o.eq_ignore_ascii_case(OWNER)) && repo["archived"] != true && repo["fork"] != true
}

/// The program of a repository, when its release has a setup with a checksum.
fn tool(repo: &Value, release: &Value) -> Option<Tool> {
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let (name, asset) = release["assets"].as_array()?.iter().find_map(|a| Some((program(a["name"].as_str()?)?, a)))?;
    // The same name in another spelling: the repository says how the program is called.
    let repo_name = s(&repo["name"]);
    let name = if version::key(&repo_name) == version::key(&name) { repo_name.clone() } else { name };
    Some(Tool {
        name,
        repo: repo_name,
        about: s(&repo["description"]),
        private: repo["private"] == true,
        version: s(&release["tag_name"]).trim_start_matches(['v', 'V']).to_string(),
        date: s(&release["published_at"]).chars().take(10).collect(),
        notes: s(&release["body"]).replace('\r', ""),
        page: s(&release["html_url"]),
        setup: Setup {
            file: s(&asset["name"]),
            url: s(&asset["url"]),
            size: asset["size"].as_u64().unwrap_or(0),
            sha256: s(&asset["digest"]).strip_prefix("sha256:").unwrap_or_default().to_ascii_lowercase(),
        },
    })
}

/// "GitCraft-Setup-0.6.3.exe" → "GitCraft"; `None` for other files.
fn program(file: &str) -> Option<String> {
    let lower = file.to_ascii_lowercase();
    if !lower.ends_with(".exe") || file.contains(['/', '\\', ':']) {
        return None;
    }
    let name = file[..lower.find("setup")?].trim_end_matches(['-', '_', ' ', '.']);
    (!name.is_empty()).then(|| name.to_string())
}

/// "0.10.0" is newer than "0.9.9".
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        let core = v.trim().trim_start_matches(['v', 'V']).split(['-', '+', ' ']).next().unwrap_or_default().to_string();
        let mut p: Vec<u64> = core.split('.').map(|n| n.parse().unwrap_or(0)).collect();
        while p.last() == Some(&0) {
            p.pop();
        }
        p
    };
    parts(a) > parts(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_numbers() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("v1.0", "0.9"));
        assert!(!newer("1.2.0", "1.2"));
        assert!(!newer("0.6.3", "0.6.3"));
        assert!(!newer("0.6.2", "0.6.3"));
    }

    #[test]
    fn a_setup_names_its_program() {
        assert_eq!(program("GitCraft-Setup-0.6.3.exe").as_deref(), Some("GitCraft"));
        assert_eq!(program("Tidy_Frame_setup.EXE").as_deref(), Some("Tidy_Frame"));
        for no in ["playcraft-mcp.exe", "SHA256SUMS.txt", "setup.exe", "..\\Setup.exe", "A-Setup-1.zip"] {
            assert_eq!(program(no), None, "{no}");
        }
    }

    #[test]
    fn reads_a_release() {
        let repo = serde_json::json!({"name": "GitCraft", "description": "Git", "private": true, "owner": {"login": "Wikischwemler-Ops"}});
        assert!(wanted(&repo));
        let t = tool(&repo, &serde_json::json!({"tag_name": "v0.6.3", "published_at": "2027-01-01T08:10:52Z", "body": "a\r\nb", "html_url": "p", "assets": [
            {"name": "SHA256SUMS.txt"},
            {"name": "GitCraft-Setup-0.6.3.exe", "url": "u", "size": 5, "digest": "sha256:AB"}]}))
        .unwrap();
        assert_eq!((t.name.as_str(), t.version.as_str(), t.date.as_str(), t.notes.as_str()), ("GitCraft", "0.6.3", "2027-01-01", "a\nb"));
        assert_eq!((t.setup.url.as_str(), t.setup.sha256.as_str(), t.private), ("u", "ab", true));
        assert!(tool(&repo, &serde_json::json!({"tag_name": "v1", "assets": [{"name": "x.zip"}]})).is_none());
        let named = |repo: &str, file: &str| tool(&serde_json::json!({"name": repo}), &serde_json::json!({"tag_name": "v1", "assets": [{"name": file}]})).unwrap().name;
        assert_eq!(named("Esp32_LogicAnalyzer", "Esp32LogicAnalyzer-Setup-0.5.2.exe"), "Esp32_LogicAnalyzer");
        assert_eq!(named("ScreenCraft-archiv", "ScreenCraft-Setup-0.6.23.exe"), "ScreenCraft");
    }

    #[test]
    fn a_program_from_two_repositories_is_there_once() {
        let t = |repo: &str, version: &str| Tool { name: "ScreenCraft".into(), repo: repo.into(), version: version.into(), ..Tool::default() };
        let (now, old) = (t("ScreenCraft", "0.6.24"), t("ScreenCraft-archiv", "0.6.23"));
        assert_eq!(newest(vec![now.clone(), old.clone()]), [now.clone()]);
        assert_eq!(newest(vec![old, now.clone()]), [now.clone()]);
        // The same version in both: the repository of the program itself.
        let copy = t("ScreenCraft-archiv", "0.6.24");
        assert_eq!(newest(vec![copy.clone(), now.clone()]), [now.clone()]);
        assert_eq!(newest(vec![now.clone(), copy]), [now]);
    }

    #[test]
    fn leaves_out_what_is_not_ours() {
        for r in [serde_json::json!({"owner": {"login": "other"}}), serde_json::json!({"owner": {"login": OWNER}, "archived": true})] {
            assert!(!wanted(&r));
        }
    }

    #[test]
    fn the_sign_in_goes_to_github_only() {
        let s = Source { base: GITHUB.into(), token: Some("secret".into()) };
        for url in ["https://example.com/x", "https://api.github.com.example.com/x"] {
            assert!(matches!(s.request(url, "x", 0), Err(Error::Other(_))));
        }
    }
}
