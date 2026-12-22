//! The page of a repository where it is hosted, from the address git pushes to: for the links of its
//! branches and commits. Only hosts whose addresses are known: a link that may lead nowhere is not shown.

use std::fmt::Write as _;

/// A repository's page, where its branches and commits have pages of their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Web {
    /// The repository's page: `https://`, without a slash at its end or anything secret in it.
    page: String,
    host: Host,
}

/// Who hosts it: each has addresses of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Host {
    GitHub,
    GitLab,
    Bitbucket,
    Azure,
    /// Forgejo and Gitea.
    Forge,
}

impl Host {
    /// Whose host `name` is.
    fn named(name: &str) -> Option<Self> {
        let is = |host: &str| name == host || name.strip_suffix(host).is_some_and(|under| under.ends_with('.'));
        match name {
            _ if crate::pull::is_github(name) => Some(Self::GitHub),
            // A company's own GitLab is called so more often than not.
            _ if is("gitlab.com") || name.starts_with("gitlab.") => Some(Self::GitLab),
            "bitbucket.org" => Some(Self::Bitbucket),
            _ if name == "dev.azure.com" || is("visualstudio.com") => Some(Self::Azure),
            "codeberg.org" | "gitea.com" => Some(Self::Forge),
            _ => None,
        }
    }
}

impl Web {
    /// The page of the repository git reaches at `remote`: an `https://`, `ssh://` or `git@host:path` address.
    #[must_use]
    pub fn of(remote: &str) -> Option<Self> {
        let (host, path) = split(remote.trim())?;
        // Azure DevOps has another host for SSH, and says the repository's place in another order there.
        let (host, path) = match host.as_str() {
            "ssh.dev.azure.com" | "vs-ssh.visualstudio.com" => {
                let mut parts = path.strip_prefix("v3/")?.split('/');
                let (company, project, name) = (parts.next()?, parts.next()?, parts.next()?);
                ("dev.azure.com".to_owned(), format!("{company}/{project}/_git/{name}"))
            }
            "ssh.github.com" => ("github.com".to_owned(), path),
            _ => (host, path),
        };
        let kind = Host::named(&host)?;
        let path = path.trim_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        // At least an owner and a name, and nothing that could make another address of it.
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~/%+ ".contains(&b);
        if !path.contains('/')
            || path.split('/').any(|part| part.is_empty() || part == "..")
            || !path.bytes().all(plain)
        {
            return None;
        }
        Some(Self { page: format!("https://{host}/{}", path.replace(' ', "%20")), host: kind })
    }

    /// The page of the commit `hash`.
    #[must_use]
    pub fn commit(&self, hash: &str) -> String {
        let page = &self.page;
        match self.host {
            Host::GitLab => format!("{page}/-/commit/{hash}"),
            Host::Bitbucket => format!("{page}/commits/{hash}"),
            Host::GitHub | Host::Azure | Host::Forge => format!("{page}/commit/{hash}"),
        }
    }

    /// The page of the branch `name`, as it is called there.
    #[must_use]
    pub fn branch(&self, name: &str) -> String {
        let (page, name) = (&self.page, escaped(name));
        match self.host {
            Host::GitHub => format!("{page}/tree/{name}"),
            Host::GitLab => format!("{page}/-/tree/{name}"),
            Host::Bitbucket => format!("{page}/branch/{name}"),
            Host::Azure => format!("{page}?version=GB{name}"),
            Host::Forge => format!("{page}/src/branch/{name}"),
        }
    }
}

/// The host and the path of `remote`, without who signs in: an address may hold a name and a token.
fn split(remote: &str) -> Option<(String, String)> {
    let (place, path) = if let Some((scheme, rest)) = remote.split_once("://") {
        if !["https", "http", "ssh", "git"].contains(&scheme) {
            return None;
        }
        rest.split_once('/')?
    } else {
        // `git@host:path`. A folder of Windows (`C:\code`) looks like one with a host of a single letter.
        remote.split_once(':').filter(|(place, _)| place.len() > 1 && !place.contains(['/', '\\']))?
    };
    let place = place.rsplit_once('@').map_or(place, |(_, place)| place);
    let host = place.split_once(':').map_or(place, |(host, _)| host);
    (!host.is_empty()).then(|| (host.to_ascii_lowercase(), path.to_owned()))
}

/// `name` as a part of an address: a branch's name may hold what an address has another use for.
fn escaped(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_leads_to_the_pages_of_its_host() {
        let pages = |remote: &str| Web::of(remote).map(|web| (web.commit("abc"), web.branch("fix/a#b")));
        for (remote, commit, branch) in [
            (
                "https://github.com/o/r.git",
                "https://github.com/o/r/commit/abc",
                "https://github.com/o/r/tree/fix/a%23b",
            ),
            ("git@github.com:o/r.git", "https://github.com/o/r/commit/abc", "https://github.com/o/r/tree/fix/a%23b"),
            (
                "ssh://git@ssh.github.com:443/o/r.git",
                "https://github.com/o/r/commit/abc",
                "https://github.com/o/r/tree/fix/a%23b",
            ),
            (
                "https://gitlab.example.org/g/sub/r/",
                "https://gitlab.example.org/g/sub/r/-/commit/abc",
                "https://gitlab.example.org/g/sub/r/-/tree/fix/a%23b",
            ),
            (
                "https://bitbucket.org/o/r.git",
                "https://bitbucket.org/o/r/commits/abc",
                "https://bitbucket.org/o/r/branch/fix/a%23b",
            ),
            (
                "https://me@dev.azure.com/me/My%20Project/_git/r",
                "https://dev.azure.com/me/My%20Project/_git/r/commit/abc",
                "https://dev.azure.com/me/My%20Project/_git/r?version=GBfix/a%23b",
            ),
            (
                "git@ssh.dev.azure.com:v3/me/project/r",
                "https://dev.azure.com/me/project/_git/r/commit/abc",
                "https://dev.azure.com/me/project/_git/r?version=GBfix/a%23b",
            ),
            (
                "https://codeberg.org/o/r",
                "https://codeberg.org/o/r/commit/abc",
                "https://codeberg.org/o/r/src/branch/fix/a%23b",
            ),
        ] {
            assert_eq!(pages(remote), Some((commit.to_owned(), branch.to_owned())), "{remote}");
        }
    }

    #[test]
    fn a_remote_that_leads_to_no_known_page_has_no_links() {
        // What signs in stays out of every link.
        let web = Web::of("https://jerry:ghp_secret@github.com/o/r.git").expect("a page");
        assert_eq!(web.page, "https://github.com/o/r");
        for remote in [
            "",
            "C:\\code\\origin.git",
            "/srv/git/r.git",
            "../origin.git",
            "file:///srv/git/r.git",
            "https://git.example.com/o/r.git",
            "https://github.com.example.com/o/r",
            "https://evilgitlab.com/o/r",
            "https://github.com/r",
            "https://github.com/o/../r",
            "https://github.com/o/r?x=1",
            "git@work:o/r.git",
            "git@ssh.dev.azure.com:v3/me",
            "javascript://github.com/o/r",
        ] {
            assert_eq!(Web::of(remote), None, "{remote}");
        }
    }
}
