//! Repositories the Hub reads from or installs from, and their URLs.

/// A GitHub repository and its default branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Repo {
    pub owner: &'static str,
    pub name: &'static str,
    pub branch: &'static str,
}

impl Repo {
    /// "owner/name".
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

pub const GAME_REPO: Repo = Repo {
    owner: "0AuBSQ",
    name: "OpenTaiko",
    branch: "main",
};
pub const HUB_REPO: Repo = Repo {
    owner: "OpenTaiko",
    name: "OpenTaiko-Hub",
    branch: "main",
};
pub const SOUNDTRACK_REPO: Repo = Repo {
    owner: "OpenTaiko",
    name: "OpenTaiko-Soundtrack",
    branch: "main",
};
pub const SKINS_REPO: Repo = Repo {
    owner: "OpenTaiko",
    name: "OpenTaiko-Skins",
    branch: "main",
};

/// Every repository downloads may come from (the download allow-list).
pub const REPOSITORIES: [Repo; 4] = [GAME_REPO, HUB_REPO, SKINS_REPO, SOUNDTRACK_REPO];

/// The repository's GitHub API root, `.../repos/<owner>/<name>`.
pub fn api_url(repo: &Repo) -> String {
    format!("https://api.github.com/repos/{}/{}", repo.owner, repo.name)
}

/// A file of the repository's default branch, served as is; empty `path` gives the root.
pub fn raw_url(repo: &Repo, path: &str) -> String {
    raw_url_at(repo, repo.branch, path)
}

/// Like [`raw_url`] at a branch, tag or commit.
pub fn raw_url_at(repo: &Repo, git_ref: &str, path: &str) -> String {
    let base = format!(
        "https://raw.githubusercontent.com/{}/{}/{}",
        repo.owner, repo.name, git_ref
    );
    if path.is_empty() {
        base
    } else {
        format!("{base}/{path}")
    }
}

/// The repository's page, or a page below it (`releases/latest`, `issues`).
pub fn page_url(repo: &Repo, path: &str) -> String {
    let base = format!("https://github.com/{}/{}", repo.owner, repo.name);
    if path.is_empty() {
        base
    } else {
        format!("{base}/{path}")
    }
}

/// A source archive of one commit.
pub fn source_zip_url(repo: &Repo, sha: &str) -> String {
    format!("https://codeload.github.com/{}/{}/zip/{}", repo.owner, repo.name, sha)
}

/// Percent-encodes like JavaScript's encodeURIComponent.
pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_addresses_the_hub_used_before() {
        assert_eq!(
            raw_url(&SOUNDTRACK_REPO, "soundtrack_info.json"),
            "https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Soundtrack/main/soundtrack_info.json"
        );
        assert_eq!(api_url(&GAME_REPO), "https://api.github.com/repos/0AuBSQ/OpenTaiko");
        assert_eq!(
            page_url(&HUB_REPO, "releases/latest"),
            "https://github.com/OpenTaiko/OpenTaiko-Hub/releases/latest"
        );
        assert_eq!(
            source_zip_url(&GAME_REPO, "abc"),
            "https://codeload.github.com/0AuBSQ/OpenTaiko/zip/abc"
        );
    }

    #[test]
    fn root_urls_have_no_trailing_slash() {
        assert_eq!(
            raw_url(&SOUNDTRACK_REPO, ""),
            "https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Soundtrack/main"
        );
        assert_eq!(page_url(&HUB_REPO, ""), "https://github.com/OpenTaiko/OpenTaiko-Hub");
    }

    #[test]
    fn allow_list_holds_the_four_repositories() {
        let mut slugs: Vec<String> = REPOSITORIES.iter().map(|r| r.slug().to_lowercase()).collect();
        slugs.sort();
        assert_eq!(
            slugs,
            [
                "0aubsq/opentaiko",
                "opentaiko/opentaiko-hub",
                "opentaiko/opentaiko-skins",
                "opentaiko/opentaiko-soundtrack"
            ]
        );
    }

    #[test]
    fn encodes_like_encode_uri_component() {
        assert_eq!(encode_uri_component("0.6.0.83"), "0.6.0.83");
        assert_eq!(encode_uri_component("a b/c+é"), "a%20b%2Fc%2B%C3%A9");
        assert_eq!(encode_uri_component("it's(ok)!"), "it's(ok)!");
    }
}
