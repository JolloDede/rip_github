//! The addresses a repository can be cloned from, as the visitor reaches the server.

use axum::http::{HeaderMap, header};

/// Where to clone a repository from, over each transport the server runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloneUrls {
    /// `http://{host}/{owner}/{name}.git`, from the request's `Host` header.
    /// `https` when a proxy in front says so with `X-Forwarded-Proto`.
    pub http: Option<String>,
    /// `ssh://git@{host}:{port}/{owner}/{name}.git`; `None` when SSH is off.
    pub ssh: Option<String>,
}

impl CloneUrls {
    pub fn new(headers: &HeaderMap, owner: &str, name: &str) -> Self {
        Self::with_ssh_port(headers, owner, name, rip_api::ssh_port())
    }

    fn with_ssh_port(headers: &HeaderMap, owner: &str, name: &str, ssh_port: Option<String>) -> Self {
        let get = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
        let Some(host) = get(header::HOST.as_str()) else {
            return Self::default();
        };
        // Only ever shown to the visitor who sent the header. Several proxies
        // make it a list, the one the visitor talks to first.
        let https = get("x-forwarded-proto")
            .and_then(|list| list.split(',').next())
            .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"));
        let scheme = if https { "https" } else { "http" };
        // `example.com:8080` and `[::1]:8080` lose the web port; SSH has its own.
        let hostname = match host.rsplit_once(':') {
            Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
            _ => host,
        };
        Self {
            http: Some(format!("{scheme}://{host}/{owner}/{name}.git")),
            ssh: ssh_port.map(|port| format!("ssh://git@{hostname}:{port}/{owner}/{name}.git")),
        }
    }

    /// The URLs with a label each, HTTP first.
    pub fn list(&self) -> Vec<(&'static str, &str)> {
        [("HTTP", self.http.as_deref()), ("SSH", self.ssh.as_deref())]
            .into_iter()
            .filter_map(|(label, url)| Some((label, url?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_follow_the_request_and_the_ssh_port() {
        let mut headers = HeaderMap::new();
        assert_eq!(CloneUrls::new(&headers, "ada", "site"), CloneUrls::default());

        headers.insert(header::HOST, "git.test:8080".parse().unwrap());
        let urls = CloneUrls::with_ssh_port(&headers, "ada", "site", Some("22".into()));
        assert_eq!(urls.http.as_deref(), Some("http://git.test:8080/ada/site.git"));
        assert_eq!(urls.ssh.as_deref(), Some("ssh://git@git.test:22/ada/site.git"));

        headers.insert(header::HOST, "git.test".parse().unwrap());
        headers.insert("x-forwarded-proto", "https, http".parse().unwrap());
        let urls = CloneUrls::with_ssh_port(&headers, "ada", "site", None);
        assert_eq!(urls.http.as_deref(), Some("https://git.test/ada/site.git"));
        assert_eq!(urls.ssh, None);
    }
}
