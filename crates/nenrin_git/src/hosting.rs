//! The web pages of a repository on GitHub, GitLab, and Bitbucket.

use std::fmt::Write as _;

use crate::Oid;

/// The public servers of the services.
const PUBLIC_HOSTS: [&str; 3] = ["github.com", "gitlab.com", "bitbucket.org"];

/// Creates the addresses of web pages from the address of a remote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebPages {
    service: Service,
    /// The page of the repository without a slash at the end.
    repository: String,
}

/// The services differ in the addresses of their pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Service {
    GitHub,
    GitLab,
    /// The public server of Bitbucket.
    BitbucketCloud,
    /// A server of a company with Bitbucket.
    BitbucketServer,
}

impl WebPages {
    /// Reads the address of a remote, such as `git@github.com:owner/name.git`.
    /// Returns `None` if the address does not belong to a known service.
    ///
    /// A server of a company belongs to a service if its name contains the name of
    /// the service.
    pub fn from_remote(url: &str) -> Option<Self> {
        let Address { origin, host, path } = Address::parse(url)?;
        let service = if host.contains("github") {
            Service::GitHub
        } else if host.contains("gitlab") {
            Service::GitLab
        } else if host == "bitbucket.org" {
            Service::BitbucketCloud
        } else if host.contains("bitbucket") {
            Service::BitbucketServer
        } else {
            return None;
        };
        let path = path.trim_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        let segments: Vec<String> = path.split('/').map(escape).collect();
        let [folders @ .., owner, name] = &segments[..] else {
            return None;
        };
        if segments.iter().any(String::is_empty) {
            return None;
        }
        let path = if service == Service::BitbucketServer {
            // The address for Git contains `scm` in place of `projects`.
            let folders = folders.strip_suffix(&["scm".to_owned()]).unwrap_or(folders);
            let pages = ["projects", owner, "repos", name];
            let folders = folders.iter().map(String::as_str);
            folders.chain(pages).collect::<Vec<_>>().join("/")
        } else {
            segments.join("/")
        };
        Some(Self {
            service,
            repository: format!("{origin}/{path}"),
        })
    }

    /// Returns the name of the service, such as `GitHub`.
    pub fn service(&self) -> &'static str {
        match self.service {
            Service::GitHub => "GitHub",
            Service::GitLab => "GitLab",
            Service::BitbucketCloud | Service::BitbucketServer => "Bitbucket",
        }
    }

    /// Returns the page of the repository.
    pub fn repository(&self) -> String {
        self.repository.clone()
    }

    /// Returns the page of a commit.
    pub fn commit(&self, id: Oid) -> String {
        let folder = match self.service {
            Service::GitHub => "commit",
            Service::GitLab => "-/commit",
            Service::BitbucketCloud | Service::BitbucketServer => "commits",
        };
        format!("{}/{folder}/{id}", self.repository)
    }

    /// Returns the page of a branch.
    pub fn branch(&self, name: &str) -> String {
        let folder = match self.service {
            Service::GitHub => "tree/",
            Service::GitLab => "-/tree/",
            Service::BitbucketCloud => "branch/",
            Service::BitbucketServer => "browse?at=refs/heads/",
        };
        format!("{}/{folder}{}", self.repository, escape(name))
    }

    /// Returns the page with the commits of a branch that `base` does not contain.
    pub fn compare(&self, base: &str, branch: &str) -> String {
        let (base, branch) = (escape(base), escape(branch));
        let page = match self.service {
            Service::GitHub => format!("compare/{base}...{branch}"),
            Service::GitLab => format!("-/compare/{base}...{branch}"),
            // The escaped character separates the names.
            Service::BitbucketCloud => format!("branches/compare/{branch}%0D{base}"),
            Service::BitbucketServer => format!(
                "compare/commits?sourceBranch=refs/heads/{branch}&targetBranch=refs/heads/{base}"
            ),
        };
        format!("{}/{page}", self.repository)
    }

    /// Returns the page that creates a pull request or a merge request for a
    /// branch.
    pub fn new_request(&self, branch: &str) -> String {
        let folder = match self.service {
            Service::GitHub => "pull/new/",
            Service::GitLab => "-/merge_requests/new?merge_request%5Bsource_branch%5D=",
            Service::BitbucketCloud => "pull-requests/new?source=",
            Service::BitbucketServer => "pull-requests?create&sourceBranch=refs/heads/",
        };
        format!("{}/{folder}{}", self.repository, escape(branch))
    }
}

/// The parts of the address of a remote.
struct Address<'a> {
    /// The address of the web server, without the name and the password of a user.
    origin: String,
    /// The name of the server in lower case, without the port.
    host: String,
    path: &'a str,
}

impl<'a> Address<'a> {
    fn parse(url: &'a str) -> Option<Self> {
        let url = url.trim();
        let (scheme, server, path) = match url.split_once("://") {
            Some((scheme, rest)) => {
                let (server, path) = rest.split_once('/')?;
                (scheme.to_lowercase(), server, path)
            }
            // The short form of SSH has a colon before the path.
            None => {
                let (server, path) = url.split_once(':')?;
                if server.contains('/') {
                    return None;
                }
                ("ssh".to_owned(), server, path)
            }
        };
        let server = server.rsplit('@').next()?.to_lowercase();
        let host = server.split(':').next()?;
        match scheme.as_str() {
            "http" | "https" => Some(Self {
                origin: format!("{scheme}://{server}"),
                host: host.to_owned(),
                path,
            }),
            // The port does not belong to the web server.
            "ssh" | "git" | "git+ssh" | "ssh+git" => {
                let host = web_host(host);
                Some(Self {
                    origin: format!("https://{host}"),
                    host: host.to_owned(),
                    path,
                })
            }
            _ => None,
        }
    }
}

/// Returns the web server that belongs to a server for SSH.
fn web_host(host: &str) -> &str {
    let is_other_name = |public: &&str| {
        // The services accept SSH on the port of HTTPS under another name.
        let is_alternative = ["ssh.", "altssh."]
            .iter()
            .any(|prefix| host.strip_prefix(prefix) == Some(*public));
        // Users with two accounts often configure a name such as
        // `github.com-work`.
        let is_alias = host
            .strip_prefix(public)
            .is_some_and(|rest| rest.starts_with('-'));
        is_alternative || is_alias
    };
    PUBLIC_HOSTS.into_iter().find(is_other_name).unwrap_or(host)
}

/// Replaces the characters that have a meaning in an address. A slash remains.
fn escape(text: &str) -> String {
    text.bytes().fold(String::new(), |mut escaped, byte| {
        if byte.is_ascii_alphanumeric() || b"-_.~/".contains(&byte) {
            escaped.push(char::from(byte));
        } else {
            // Writing to a string never fails.
            let _ = write!(escaped, "%{byte:02X}");
        }
        escaped
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(url: &str) -> WebPages {
        WebPages::from_remote(url).unwrap_or_else(|| panic!("{url}"))
    }

    #[test]
    fn compares_a_branch_with_another_branch() {
        for (url, service, page) in [
            (
                "https://github.com/owner/name",
                "GitHub",
                "https://github.com/owner/name/compare/main...fix/%231",
            ),
            (
                "https://gitlab.com/owner/name",
                "GitLab",
                "https://gitlab.com/owner/name/-/compare/main...fix/%231",
            ),
            (
                "https://bitbucket.org/owner/name",
                "Bitbucket",
                "https://bitbucket.org/owner/name/branches/compare/fix/%231%0Dmain",
            ),
            (
                "https://bitbucket.example.com/scm/key/name.git",
                "Bitbucket",
                "https://bitbucket.example.com/projects/key/repos/name/compare/commits\
                 ?sourceBranch=refs/heads/fix/%231&targetBranch=refs/heads/main",
            ),
        ] {
            let pages = pages(url);
            assert_eq!(pages.service(), service);
            assert_eq!(pages.compare("main", "fix/#1"), page);
        }
    }

    #[test]
    fn reads_the_forms_of_an_address() {
        for url in [
            "git@github.com:owner/name.git",
            "github.com:owner/name",
            "git@github.com:/owner/name.git/",
            "ssh://git@github.com/owner/name.git",
            "ssh://git@ssh.github.com:443/owner/name.git",
            "git@github.com-work:owner/name.git",
            "git://github.com/owner/name.git",
            "https://github.com/owner/name.git",
            "https://github.com/owner/name/",
            "HTTPS://GitHub.com/owner/name",
            "https://user:pa@ss@github.com/owner/name.git",
            "https://token@github.com/owner/name.git",
        ] {
            assert_eq!(
                pages(url).repository(),
                "https://github.com/owner/name",
                "{url}"
            );
        }
    }

    #[test]
    fn a_page_belongs_to_a_service() {
        for (url, service) in [
            ("git@github.com:owner/name.git", "GitHub"),
            ("https://gitlab.example.com/owner/name.git", "GitLab"),
            ("https://bitbucket.org/owner/name.git", "Bitbucket"),
        ] {
            assert_eq!(pages(url).service(), service);
        }
    }

    #[test]
    fn other_addresses_have_no_pages() {
        for url in [
            "",
            "/repositories/github/name.git",
            "./github:owner/name",
            "file:///github.com/owner/name.git",
            "https://example.com/owner/name.git",
            "https://example.com/github.com/owner/name.git",
            "https://github.com",
            "https://github.com/name.git",
            "https://github.com//name.git",
        ] {
            assert_eq!(WebPages::from_remote(url), None, "{url}");
        }
    }

    #[test]
    fn only_a_web_address_keeps_the_port() {
        assert_eq!(
            pages("http://user@gitlab.example.com:8080/a/b/c.git").repository(),
            "http://gitlab.example.com:8080/a/b/c"
        );
        assert_eq!(
            pages("ssh://git@gitlab.example.com:2222/a/b/c.git").repository(),
            "https://gitlab.example.com/a/b/c"
        );
    }

    #[test]
    fn each_service_has_its_own_pages() {
        let id: Oid = "0123456789abcdef0123456789abcdef01234567".parse().unwrap();
        let branch = "feature/#1 50%&日";
        let escaped = "feature/%231%2050%25%26%E6%97%A5";
        for (url, commit, page, request) in [
            (
                "git@github.example.com:owner/name.git",
                "https://github.example.com/owner/name/commit/",
                "https://github.example.com/owner/name/tree/",
                "https://github.example.com/owner/name/pull/new/",
            ),
            (
                "git@gitlab.com:group/sub/name.git",
                "https://gitlab.com/group/sub/name/-/commit/",
                "https://gitlab.com/group/sub/name/-/tree/",
                "https://gitlab.com/group/sub/name/-/merge_requests/new\
                 ?merge_request%5Bsource_branch%5D=",
            ),
            (
                "git@bitbucket.org:owner/name.git",
                "https://bitbucket.org/owner/name/commits/",
                "https://bitbucket.org/owner/name/branch/",
                "https://bitbucket.org/owner/name/pull-requests/new?source=",
            ),
            (
                "https://bitbucket.example.com/git/scm/key/name.git",
                "https://bitbucket.example.com/git/projects/key/repos/name/commits/",
                "https://bitbucket.example.com/git/projects/key/repos/name/browse\
                 ?at=refs/heads/",
                "https://bitbucket.example.com/git/projects/key/repos/name/pull-requests\
                 ?create&sourceBranch=refs/heads/",
            ),
        ] {
            let pages = pages(url);
            assert_eq!(pages.commit(id), format!("{commit}{id}"));
            assert_eq!(pages.branch(branch), format!("{page}{escaped}"));
            assert_eq!(pages.new_request(branch), format!("{request}{escaped}"));
        }
        assert_eq!(
            pages("ssh://git@bitbucket.example.com:7999/~user/name.git").repository(),
            "https://bitbucket.example.com/projects/~user/repos/name"
        );
    }
}
