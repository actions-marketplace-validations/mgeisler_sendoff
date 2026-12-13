//! GitHub REST v3 client backed by `gh api`.

use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Output, Stdio};
use std::str::FromStr;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// GitHub repository identifier (`owner/name`).
///
/// # Examples
///
/// ```
/// use sendoff::github::RepoId;
///
/// # fn main() -> Result<(), sendoff::github::GitHubError> {
/// let repo: RepoId = "mgeisler/sendoff".parse()?;
/// assert_eq!(repo.owner, "mgeisler");
/// assert_eq!(repo.name, "sendoff");
/// assert_eq!(repo.to_string(), "mgeisler/sendoff");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoId {
    /// Repository owner login or organization.
    pub owner: String,
    /// Repository name.
    pub name: String,
}

impl FromStr for RepoId {
    type Err = GitHubError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        let Some((owner, name)) = trimmed.split_once('/') else {
            return Err(GitHubError::InvalidRepository(String::from(s)));
        };
        if owner.is_empty() || name.is_empty() || name.contains('/') {
            return Err(GitHubError::InvalidRepository(String::from(s)));
        }
        Ok(Self {
            owner: String::from(owner),
            name: String::from(name),
        })
    }
}

impl fmt::Display for RepoId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// Error returned by GitHub client operations.
#[derive(Debug, Error)]
pub enum GitHubError {
    /// Repository slug is not in `owner/name` format.
    #[error("invalid GitHub repository {0:?}: expected owner/name")]
    InvalidRepository(String),
    /// A `gh api` subprocess exited with a non-zero status.
    #[error("`gh api {endpoint}` failed ({status}): {detail}")]
    CommandFailed {
        /// API endpoint passed to `gh api`.
        endpoint: String,
        /// Exit status returned by `gh`.
        status: ExitStatus,
        /// Trimmed stderr, or stdout if stderr is empty.
        detail: String,
    },
    /// Failed to serialize or parse JSON for `gh api`.
    #[error("JSON error for {endpoint}: {source}")]
    Json {
        /// API endpoint.
        endpoint: String,
        /// Underlying JSON error.
        #[source]
        source: serde_json::Error,
    },
    /// Process or pipe I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// GitHub user profile (`GET /users/{username}`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GitHubUser {
    /// Numeric GitHub user ID.
    pub id: u64,
    /// GitHub handle.
    pub login: String,
    /// Optional public display name.
    pub name: Option<String>,
    /// Optional public email address.
    pub email: Option<String>,
}

impl GitHubUser {
    /// Resolve `(user.name, user.email)` for Git commits, falling back
    /// to `<id>+<login>@users.noreply.github.com`.
    ///
    /// # Examples
    ///
    /// ```
    /// use sendoff::github::GitHubUser;
    ///
    /// let user = GitHubUser {
    ///     id: 7,
    ///     login: String::from("alice"),
    ///     name: Some(String::from("Alice")),
    ///     email: None,
    /// };
    /// let (name, email) = user.git_identity();
    /// assert_eq!(name, "Alice");
    /// assert_eq!(email, "7+alice@users.noreply.github.com");
    /// ```
    pub fn git_identity(&self) -> (String, String) {
        let name = match self.name.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() => String::from(name),
            _ => self.login.clone(),
        };
        let email = match self.email.as_deref().map(str::trim) {
            Some(email) if !email.is_empty() => String::from(email),
            _ => format!("{}+{}@users.noreply.github.com", self.id, self.login),
        };
        (name, email)
    }
}

/// GitHub repository metadata (`GET /repos/{owner}/{repo}`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Repository {
    /// Numeric repository ID.
    pub id: u64,
    /// Short repository name.
    pub name: String,
    /// Full `owner/name` slug.
    pub full_name: String,
    /// Default branch name.
    pub default_branch: String,
    /// Web URL.
    pub html_url: String,
}

/// Pull request search item returned by `GET /search/issues`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SearchIssueItem {
    /// Pull request number.
    pub number: u64,
    /// Pull request title.
    pub title: String,
    /// Web URL of the pull request.
    pub html_url: String,
}

#[derive(Debug, Deserialize)]
struct SearchIssuesPage {
    items: Vec<SearchIssueItem>,
}

/// Repository reference attached to a pull request head or base.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PullRequestRepo {
    /// Numeric repository ID.
    pub id: u64,
}

/// Branch side of a GitHub pull request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PullRequestBranch {
    /// Branch name (`ref`).
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Tip commit SHA.
    pub sha: String,
    /// Source or target repository (`None` when a fork was deleted).
    pub repo: Option<PullRequestRepo>,
}

/// GitHub pull request metadata.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PullRequest {
    /// Pull request number.
    pub number: u64,
    /// Pull request title.
    pub title: String,
    /// Pull request description body.
    pub body: Option<String>,
    /// Web URL.
    pub html_url: String,
    /// State (`open` or `closed`).
    pub state: String,
    /// ISO-8601 merge timestamp when merged.
    pub merged_at: Option<String>,
    /// Merge commit SHA on the base branch.
    pub merge_commit_sha: Option<String>,
    /// Head branch metadata.
    pub head: PullRequestBranch,
    /// Base branch metadata.
    pub base: PullRequestBranch,
}

/// GitHub Release metadata.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Release {
    /// Numeric release ID.
    pub id: u64,
    /// Git tag associated with the release.
    pub tag_name: String,
    /// Release title.
    pub name: Option<String>,
    /// Web URL.
    pub html_url: String,
    /// Whether marked as pre-release.
    pub prerelease: bool,
    /// Whether marked as draft.
    pub draft: bool,
}

/// Parameters for creating a GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateRelease<'a> {
    /// Git tag name.
    pub tag_name: &'a str,
    /// Target commit SHA or branch name.
    pub target_commitish: &'a str,
    /// Release title.
    pub name: &'a str,
    /// Release notes body.
    pub body: &'a str,
    /// Mark the release as a pre-release.
    pub prerelease: bool,
    /// Mark the release as the repository's latest release.
    pub make_latest: bool,
}

#[derive(Debug, Serialize)]
struct CreatePullRequestBody<'a> {
    title: &'a str,
    head: &'a str,
    base: &'a str,
    body: &'a str,
}

#[derive(Debug, Serialize)]
struct UpdatePullRequestBody<'a> {
    title: &'a str,
    body: &'a str,
}

#[derive(Debug, Serialize)]
struct CreateReleaseBody<'a> {
    tag_name: &'a str,
    target_commitish: &'a str,
    name: &'a str,
    body: &'a str,
    prerelease: bool,
    make_latest: &'a str,
}

#[derive(Debug, Clone, Copy)]
enum Method {
    Get,
    Post,
    Patch,
}

impl Method {
    fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
        }
    }
}

/// GitHub REST v3 client backed by `gh api`.
#[derive(Debug, Clone)]
pub struct GitHubClient {
    gh_bin: PathBuf,
    token: Option<String>,
}

impl GitHubClient {
    /// Construct a client invoking `gh` from `PATH`.
    ///
    /// When `token` is `Some`, it is passed via `GH_TOKEN`; otherwise
    /// `gh` uses its existing authentication (`GH_TOKEN`,
    /// `GITHUB_TOKEN`, or `gh auth login`).
    pub fn new(token: Option<String>) -> Self {
        Self::with_gh_bin("gh", token)
    }

    /// Construct a client using an explicit `gh` binary path.
    pub fn with_gh_bin(gh_bin: impl Into<PathBuf>, token: Option<String>) -> Self {
        Self {
            gh_bin: gh_bin.into(),
            token,
        }
    }

    fn run_api(
        &self,
        method: Method,
        endpoint: &str,
        extra_args: &[String],
        stdin_json: Option<&[u8]>,
    ) -> Result<Output, GitHubError> {
        let mut cmd = Command::new(&self.gh_bin);
        cmd.args([
            "api",
            "--method",
            method.as_str(),
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "X-GitHub-Api-Version: 2022-11-28",
        ]);
        cmd.args(extra_args);
        if stdin_json.is_some() {
            cmd.args(["--input", "-"]);
        }
        cmd.arg(endpoint);

        if let Some(token) = &self.token {
            cmd.env("GH_TOKEN", token);
        }

        if let Some(payload) = stdin_json {
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn()?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(payload)?;
            }
            Ok(child.wait_with_output()?)
        } else {
            Ok(cmd.output()?)
        }
    }

    fn get_json<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        extra_args: &[String],
    ) -> Result<T, GitHubError> {
        let output = self.run_api(Method::Get, endpoint, extra_args, None)?;
        if !output.status.success() {
            return Err(command_failed(endpoint, &output));
        }
        serde_json::from_slice(&output.stdout).map_err(|source| GitHubError::Json {
            endpoint: String::from(endpoint),
            source,
        })
    }

    fn send_json<Req: Serialize, Res: DeserializeOwned>(
        &self,
        method: Method,
        endpoint: &str,
        payload: &Req,
    ) -> Result<Res, GitHubError> {
        let body = serde_json::to_vec(payload).map_err(|source| GitHubError::Json {
            endpoint: String::from(endpoint),
            source,
        })?;
        let output = self.run_api(method, endpoint, &[], Some(&body))?;
        if !output.status.success() {
            return Err(command_failed(endpoint, &output));
        }
        serde_json::from_slice(&output.stdout).map_err(|source| GitHubError::Json {
            endpoint: String::from(endpoint),
            source,
        })
    }

    /// Fetch user profile metadata (`GET /users/{username}`).
    pub fn get_user(&self, username: &str) -> Result<GitHubUser, GitHubError> {
        let endpoint = format!("/users/{username}");
        self.get_json(&endpoint, &[])
    }

    /// Fetch repository metadata (`GET /repos/{owner}/{repo}`).
    pub fn get_repository(&self, repo: &RepoId) -> Result<Repository, GitHubError> {
        let endpoint = format!("/repos/{}/{}", repo.owner, repo.name);
        self.get_json(&endpoint, &[])
    }

    /// Search merged pull requests targeting `base_branch` with merge
    /// timestamps at or after `merged_after_iso`, following pagination
    /// across all result pages.
    pub fn search_merged_prs(
        &self,
        repo: &RepoId,
        base_branch: &str,
        merged_after_iso: &str,
    ) -> Result<Vec<SearchIssueItem>, GitHubError> {
        let query = format!(
            "repo:{}/{} is:pr is:merged base:{base_branch} merged:>={merged_after_iso}",
            repo.owner, repo.name,
        );
        let args = vec![
            String::from("--paginate"),
            String::from("--slurp"),
            String::from("-f"),
            format!("q={query}"),
            String::from("-f"),
            String::from("sort=updated"),
            String::from("-f"),
            String::from("order=asc"),
            String::from("-F"),
            String::from("per_page=100"),
        ];
        let pages: Vec<SearchIssuesPage> = self.get_json("/search/issues", &args)?;
        let mut items = Vec::new();
        for page in pages {
            items.extend(page.items);
        }
        Ok(items)
    }

    /// Fetch full pull request details
    /// (`GET /repos/{owner}/{repo}/pulls/{number}`).
    pub fn get_pull_request(&self, repo: &RepoId, number: u64) -> Result<PullRequest, GitHubError> {
        let endpoint = format!("/repos/{}/{}/pulls/{number}", repo.owner, repo.name);
        self.get_json(&endpoint, &[])
    }

    /// List pull requests associated with commit `sha`
    /// (`GET /repos/{owner}/{repo}/commits/{sha}/pulls`).
    pub fn list_commit_pulls(
        &self,
        repo: &RepoId,
        sha: &str,
    ) -> Result<Vec<PullRequest>, GitHubError> {
        let endpoint = format!("/repos/{}/{}/commits/{sha}/pulls", repo.owner, repo.name);
        self.get_json(&endpoint, &[])
    }

    /// List open pull requests from `head_branch` targeting
    /// `base_branch`.
    pub fn list_open_prs_for_head(
        &self,
        repo: &RepoId,
        head_branch: &str,
        base_branch: &str,
    ) -> Result<Vec<PullRequest>, GitHubError> {
        let endpoint = format!("/repos/{}/{}/pulls", repo.owner, repo.name);
        let args = vec![
            String::from("-f"),
            String::from("state=open"),
            String::from("-f"),
            format!("head={}:{head_branch}", repo.owner),
            String::from("-f"),
            format!("base={base_branch}"),
        ];
        self.get_json(&endpoint, &args)
    }

    /// Open a pull request (`POST /repos/{owner}/{repo}/pulls`).
    pub fn create_pull_request(
        &self,
        repo: &RepoId,
        title: &str,
        head: &str,
        base: &str,
        body: &str,
    ) -> Result<PullRequest, GitHubError> {
        let endpoint = format!("/repos/{}/{}/pulls", repo.owner, repo.name);
        let payload = CreatePullRequestBody {
            title,
            head,
            base,
            body,
        };
        self.send_json(Method::Post, &endpoint, &payload)
    }

    /// Update an existing pull request's title and body
    /// (`PATCH /repos/{owner}/{repo}/pulls/{number}`).
    pub fn update_pull_request(
        &self,
        repo: &RepoId,
        number: u64,
        title: &str,
        body: &str,
    ) -> Result<PullRequest, GitHubError> {
        let endpoint = format!("/repos/{}/{}/pulls/{number}", repo.owner, repo.name);
        let payload = UpdatePullRequestBody { title, body };
        self.send_json(Method::Patch, &endpoint, &payload)
    }

    /// Fetch a GitHub Release by tag name, returning `Ok(None)` on 404.
    pub fn get_release_by_tag(
        &self,
        repo: &RepoId,
        tag: &str,
    ) -> Result<Option<Release>, GitHubError> {
        let endpoint = format!("/repos/{}/{}/releases/tags/{tag}", repo.owner, repo.name);
        let output = self.run_api(Method::Get, &endpoint, &[], None)?;
        if !output.status.success() {
            if is_http_404(&output) {
                return Ok(None);
            }
            return Err(command_failed(&endpoint, &output));
        }
        let release = serde_json::from_slice(&output.stdout)
            .map_err(|source| GitHubError::Json { endpoint, source })?;
        Ok(Some(release))
    }

    /// Create a GitHub Release
    /// (`POST /repos/{owner}/{repo}/releases`).
    pub fn create_release(
        &self,
        repo: &RepoId,
        params: &CreateRelease<'_>,
    ) -> Result<Release, GitHubError> {
        let endpoint = format!("/repos/{}/{}/releases", repo.owner, repo.name);
        let payload = CreateReleaseBody {
            tag_name: params.tag_name,
            target_commitish: params.target_commitish,
            name: params.name,
            body: params.body,
            prerelease: params.prerelease,
            make_latest: if params.make_latest { "true" } else { "false" },
        };
        self.send_json(Method::Post, &endpoint, &payload)
    }
}

fn command_failed(endpoint: &str, output: &Output) -> GitHubError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    GitHubError::CommandFailed {
        endpoint: String::from(endpoint),
        status: output.status,
        detail: String::from(detail),
    }
}

fn is_http_404(output: &Output) -> bool {
    let stderr = String::from_utf8_lossy(&output.stderr);
    stderr.contains("HTTP 404")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{Value, json};
    use tempfile::TempDir;

    use super::*;

    fn test_repo() -> RepoId {
        RepoId {
            owner: String::from("mgeisler"),
            name: String::from("sendoff"),
        }
    }

    #[test]
    fn parses_valid_repo_id() -> Result<(), GitHubError> {
        assert_eq!(
            RepoId::from_str("mgeisler/sendoff")?,
            RepoId {
                owner: String::from("mgeisler"),
                name: String::from("sendoff"),
            }
        );
        Ok(())
    }

    #[test]
    fn rejects_invalid_repo_id() {
        assert!(matches!(
            RepoId::from_str("invalid"),
            Err(GitHubError::InvalidRepository(_))
        ));
        assert!(matches!(
            RepoId::from_str("a/b/c"),
            Err(GitHubError::InvalidRepository(_))
        ));
    }

    #[test]
    fn git_identity_uses_profile_name_and_email() {
        let user = GitHubUser {
            id: 42,
            login: String::from("mgeisler"),
            name: Some(String::from("Martin Geisler")),
            email: Some(String::from("martin@geisler.net")),
        };
        let (name, email) = user.git_identity();
        assert_eq!(name, "Martin Geisler");
        assert_eq!(email, "martin@geisler.net");
    }

    #[test]
    fn git_identity_falls_back_to_noreply_email() {
        let user = GitHubUser {
            id: 42,
            login: String::from("mgeisler"),
            name: None,
            email: Some(String::new()),
        };
        let (name, email) = user.git_identity();
        assert_eq!(name, "mgeisler");
        assert_eq!(email, "42+mgeisler@users.noreply.github.com");
    }

    #[cfg(unix)]
    struct LoggedCall {
        token: String,
        args: Vec<String>,
        stdin: String,
    }

    #[cfg(unix)]
    struct FakeGh {
        _dir: TempDir,
        bin: PathBuf,
        token_log: PathBuf,
        args_log: PathBuf,
        stdin_log: PathBuf,
    }

    #[cfg(unix)]
    impl FakeGh {
        fn json(stdout: &Value) -> anyhow::Result<Self> {
            Self::new(&stdout.to_string(), "", 0)
        }

        fn error(stderr: &str, exit_code: i32) -> anyhow::Result<Self> {
            Self::new("", stderr, exit_code)
        }

        fn new(stdout: &str, stderr: &str, exit_code: i32) -> anyhow::Result<Self> {
            let dir = TempDir::new()?;
            let token_log = dir.path().join("token.log");
            let args_log = dir.path().join("args.log");
            let stdin_log = dir.path().join("stdin.log");
            let stdout_file = dir.path().join("stdout");
            let stderr_file = dir.path().join("stderr");
            fs::write(&stdout_file, stdout)?;
            fs::write(&stderr_file, stderr)?;

            let bin = dir.path().join("fake-gh");
            // Stub `gh` executable that logs `GH_TOKEN`, one argv item
            // per line, and stdin (when `--input` is passed), then
            // replays the fixture stdout/stderr and exit code.
            let script = textwrap::dedent(&format!(
                r#"
                #!/bin/sh
                printf '%s' "$GH_TOKEN" > '{token_log}'
                printf '%s\n' "$@" > '{args_log}'
                for arg in "$@"; do
                    if [ "$arg" = "--input" ]; then
                        cat > '{stdin_log}'
                    fi
                done
                cat '{stdout_file}'
                cat '{stderr_file}' >&2
                exit {exit_code}
                "#,
                token_log = token_log.display(),
                args_log = args_log.display(),
                stdin_log = stdin_log.display(),
                stdout_file = stdout_file.display(),
                stderr_file = stderr_file.display(),
            ));
            // Create the executable in a child process so no concurrent
            // test thread can inherit a writable fd across fork (ETXTBSY).
            let status = Command::new("sh")
                .args(["-c", r#"printf '%s' "$2" > "$1" && chmod 755 "$1""#, "--"])
                .arg(&bin)
                .arg(script.trim_start_matches('\n'))
                .status()?;
            assert!(status.success());

            Ok(Self {
                _dir: dir,
                bin,
                token_log,
                args_log,
                stdin_log,
            })
        }

        fn client(&self) -> GitHubClient {
            GitHubClient::with_gh_bin(&self.bin, Some(String::from("tok")))
        }

        fn logged_call(&self) -> anyhow::Result<LoggedCall> {
            let token = fs::read_to_string(&self.token_log)?;
            let args_raw = fs::read_to_string(&self.args_log)?;
            let mut args = Vec::new();
            for line in args_raw.lines() {
                args.push(String::from(line));
            }
            let stdin = if self.stdin_log.is_file() {
                fs::read_to_string(&self.stdin_log)?
            } else {
                String::new()
            };
            Ok(LoggedCall { token, args, stdin })
        }
    }

    #[cfg(unix)]
    #[test]
    fn get_user_parses_profile() -> anyhow::Result<()> {
        let gh = FakeGh::json(&json!({
            "id": 7,
            "login": "alice",
            "name": "Alice",
            "email": null,
        }))?;
        let user = gh.client().get_user("alice")?;
        assert_eq!(user.login, "alice");
        let (name, email) = user.git_identity();
        assert_eq!(name, "Alice");
        assert_eq!(email, "7+alice@users.noreply.github.com");

        let call = gh.logged_call()?;
        assert_eq!(call.token, "tok");
        assert_eq!(
            call.args,
            vec![
                "api",
                "--method",
                "GET",
                "-H",
                "Accept: application/vnd.github+json",
                "-H",
                "X-GitHub-Api-Version: 2022-11-28",
                "/users/alice",
            ]
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn get_repository_parses_metadata() -> anyhow::Result<()> {
        let gh = FakeGh::json(&json!({
            "id": 99,
            "name": "sendoff",
            "full_name": "mgeisler/sendoff",
            "default_branch": "main",
            "html_url": "https://github.com/mgeisler/sendoff",
        }))?;
        let repo = gh.client().get_repository(&test_repo())?;
        assert_eq!(repo.default_branch, "main");
        assert_eq!(repo.id, 99);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn search_merged_prs_flattens_paginated_pages() -> anyhow::Result<()> {
        let gh = FakeGh::json(&json!([
            {
                "items": [{
                    "number": 10,
                    "title": "First PR",
                    "html_url": "https://github.com/mgeisler/sendoff/pull/10",
                }],
            },
            {
                "items": [{
                    "number": 11,
                    "title": "Second PR",
                    "html_url": "https://github.com/mgeisler/sendoff/pull/11",
                }],
            },
        ]))?;
        let items = gh
            .client()
            .search_merged_prs(&test_repo(), "main", "2026-10-01T00:00:00Z")?;
        let numbers: Vec<u64> = items.into_iter().map(|i| i.number).collect();
        assert_eq!(numbers, vec![10, 11]);

        let call = gh.logged_call()?;
        assert!(call.args.iter().any(|arg| arg == "--paginate"));
        assert!(call.args.iter().any(|arg| arg == "--slurp"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn list_commit_pulls_handles_deleted_fork_repo() -> anyhow::Result<()> {
        let gh = FakeGh::json(&json!([{
            "number": 12,
            "title": "Release 0.2.0",
            "body": null,
            "html_url": "https://github.com/mgeisler/sendoff/pull/12",
            "state": "closed",
            "merged_at": "2026-11-22T12:00:00Z",
            "merge_commit_sha": "abc123",
            "head": {
                "ref": "release-0.2.0",
                "sha": "def456",
                "repo": null,
            },
            "base": {
                "ref": "main",
                "sha": "111222",
                "repo": { "id": 99 },
            },
        }]))?;
        let prs = gh.client().list_commit_pulls(&test_repo(), "abc123")?;
        assert_eq!(prs[0].head.repo, None);
        assert_eq!(prs[0].base.repo, Some(PullRequestRepo { id: 99 }));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn create_pull_request_sends_json_body() -> anyhow::Result<()> {
        let gh = FakeGh::json(&json!({
            "number": 13,
            "title": "Release sendoff 0.2.0",
            "body": "notes",
            "html_url": "https://github.com/mgeisler/sendoff/pull/13",
            "state": "open",
            "merged_at": null,
            "merge_commit_sha": null,
            "head": {
                "ref": "release-0.2.0",
                "sha": "def456",
                "repo": { "id": 99 },
            },
            "base": {
                "ref": "main",
                "sha": "111222",
                "repo": { "id": 99 },
            },
        }))?;
        let pr = gh.client().create_pull_request(
            &test_repo(),
            "Release sendoff 0.2.0",
            "release-0.2.0",
            "main",
            "notes",
        )?;
        assert_eq!(pr.number, 13);

        let call = gh.logged_call()?;
        let body: Value = serde_json::from_str(&call.stdin)?;
        assert_eq!(body["head"], "release-0.2.0");
        assert_eq!(body["base"], "main");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn get_release_by_tag_returns_none_on_404() -> anyhow::Result<()> {
        let gh = FakeGh::error("gh: Not Found (HTTP 404)\n", 1)?;
        assert_eq!(gh.client().get_release_by_tag(&test_repo(), "0.2.0")?, None);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn create_release_serializes_make_latest_flag() -> anyhow::Result<()> {
        let gh = FakeGh::json(&json!({
            "id": 501,
            "tag_name": "0.2.0",
            "name": "sendoff 0.2.0",
            "html_url": "https://github.com/mgeisler/sendoff/releases/tag/0.2.0",
            "prerelease": false,
            "draft": false,
        }))?;
        let release = gh.client().create_release(
            &test_repo(),
            &CreateRelease {
                tag_name: "0.2.0",
                target_commitish: "def456",
                name: "sendoff 0.2.0",
                body: "- Notes",
                prerelease: false,
                make_latest: false,
            },
        )?;
        assert_eq!(release.id, 501);

        let call = gh.logged_call()?;
        let body: Value = serde_json::from_str(&call.stdin)?;
        assert_eq!(body["make_latest"], "false");
        assert_eq!(body["prerelease"], false);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn non_404_api_error_returns_command_failed() -> anyhow::Result<()> {
        let gh = FakeGh::error("gh: API rate limit exceeded (HTTP 403)\n", 1)?;
        assert!(matches!(
            gh.client().get_pull_request(&test_repo(), 999),
            Err(GitHubError::CommandFailed { .. })
        ));
        Ok(())
    }
}
