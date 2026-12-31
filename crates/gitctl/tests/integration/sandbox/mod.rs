//! Real git repos in a temporary folder, for the tests of commands that work with
//! repos: a bare repo plays the git host, a clone of it pushes new commits there,
//! and clones below `root/` are what gitctl works with. git runs with an empty
//! global config, so the user's own setup never leaks in.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::common::{CONFIG, github_account, path_with_fake_clis};

/// The config `gitctl init gitlab.acme.dev` writes.
pub const WHOLE_HOST: &str = r#"[source]
provider = "gitlab"
host = "gitlab.acme.dev"
"#;

/// A folder holding the remotes and the root that is synced.
pub struct Sandbox {
    pub dir: TempDir,
}

/// A repo on the git host.
pub struct Remote {
    /// The bare repo that clones use as `origin`.
    pub path: PathBuf,
    /// A clone that [`Sandbox::push`] commits and pushes from, standing in for
    /// whoever else works on the repo.
    pub pusher: PathBuf,
    pub branch: String,
}

/// The result of one gitctl run.
pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    /// Outcome and message per repo, from `-o json` output.
    pub fn outcomes(&self) -> BTreeMap<String, (String, String)> {
        let document: Value = serde_json::from_str(&self.stdout).unwrap();
        document["repos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|repo| {
                (
                    repo["repo"].as_str().unwrap().to_owned(),
                    (
                        repo["outcome"].as_str().unwrap().to_owned(),
                        repo["message"].as_str().unwrap().to_owned(),
                    ),
                )
            })
            .collect()
    }

    /// The paths of the synced repos.
    pub fn repos(&self) -> Vec<String> {
        assert_eq!(self.code, 0, "{}", self.stderr);
        self.outcomes().into_keys().collect()
    }

    pub fn outcome(&self, repo: &str) -> String {
        self.outcomes()[repo].0.clone()
    }

    pub fn message(&self, repo: &str) -> String {
        self.outcomes()[repo].1.clone()
    }

    /// Code and message of each warning, by repo, from `-o json` output.
    pub fn warnings(&self) -> Vec<(String, String, String)> {
        let document: Value = serde_json::from_str(&self.stdout).unwrap();
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        let mut warnings = Vec::new();
        for repo in document["repos"].as_array().unwrap() {
            for warning in repo["warnings"].as_array().unwrap() {
                warnings.push((
                    text(&repo["repo"]),
                    text(&warning["code"]),
                    text(&warning["message"]),
                ));
            }
        }
        warnings
    }
}

impl Sandbox {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("gitconfig"), "").unwrap();
        fs::create_dir(dir.path().join("root")).unwrap();
        fs::create_dir(dir.path().join("glab")).unwrap();
        fs::create_dir(dir.path().join("gh")).unwrap();
        Self { dir }
    }

    /// A sandbox where `root/` is a root with `config`.
    pub fn with_config(config: &str) -> Self {
        let sandbox = Self::new();
        fs::create_dir(sandbox.path("root/.gitctl")).unwrap();
        fs::write(sandbox.path("root/.gitctl/config.toml"), config).unwrap();
        sandbox.lists(&[]);
        sandbox
    }

    /// A root for the group `acme` of a host that has `projects`. The URLs of
    /// `gitlab.com` lead to the remotes of the sandbox.
    pub fn with_projects(projects: &[Value]) -> Self {
        let sandbox = Self::with_config(CONFIG);
        sandbox.lists(projects);
        sandbox.serve("gitlab.com");
        sandbox
    }

    /// A root for `account` on GitHub, which is an `Organization` or a `User`
    /// with `repos` in its own list. The URLs of `github.com` lead to the remotes
    /// of the sandbox.
    pub fn with_github(account: &str, kind: &str, repos: &[Value]) -> Self {
        let sandbox = Self::with_config(&format!(
            "[source]\nprovider = \"github\"\nhost = \"github.com\"\ngroup = \"{account}\"\n"
        ));
        github_account(&sandbox.path("gh"), account, kind, repos);
        sandbox.serve("github.com");
        sandbox
    }

    /// A root for all of `gitlab.acme.dev`, which has `projects`.
    pub fn with_whole_host(projects: &[Value]) -> Self {
        let sandbox = Self::with_config(WHOLE_HOST);
        sandbox.lists(projects);
        sandbox.serve("gitlab.acme.dev");
        sandbox
    }

    /// Makes git find the remotes of the sandbox at the URLs of `host`.
    pub fn serve(&self, host: &str) {
        let remotes = self.path("remotes").to_str().unwrap().replace('\\', "/");
        self.add_git_config(&format!(
            "[url \"{remotes}/\"]\n\
             insteadOf = git@{host}:\n\
             insteadOf = https://{host}/\n"
        ));
    }

    /// Sets the projects the fake `glab` lists.
    pub fn lists(&self, projects: &[Value]) {
        self.glab("projects.json", &json!(projects).to_string());
    }

    /// Sets one of the files the fake `glab` answers from.
    pub fn glab(&self, file: &str, content: &str) {
        fs::write(self.path("glab").join(file), content).unwrap();
    }

    /// Replaces the config of the root by the usual source with more keys.
    pub fn configure(&self, source: &str) {
        let config = format!("{CONFIG}{source}\n");
        fs::write(self.path("root/.gitctl/config.toml"), config).unwrap();
    }

    /// Adds to the user's git config.
    pub fn add_git_config(&self, text: &str) {
        let path = self.path("gitconfig");
        let config = fs::read_to_string(&path).unwrap();
        fs::write(&path, config + text).unwrap();
    }

    /// Makes git run `script` instead of `ssh`.
    pub fn fake_ssh(&self, script: &str) {
        self.add_git_config(&format!(
            "[ssh]\nvariant = simple\n[core]\nsshCommand = \"{script}\"\n"
        ));
    }

    /// Makes every SSH connection hang for 3 seconds. Returns the file that
    /// appears if it is not stopped meanwhile.
    pub fn slow_ssh(&self) -> PathBuf {
        let shown = |path: &Path| path.to_str().unwrap().replace('\\', "/");
        let started = shown(&self.path("ssh-started"));
        let marker = self.path("ssh-still-ran");
        self.fake_ssh(&format!(
            "echo > '{started}'; sleep 3; echo > '{}'",
            shown(&marker)
        ));
        marker
    }

    /// Starts `gitctl sync` and waits until git runs the [`Self::slow_ssh`].
    pub fn start_cloning(&self) -> Child {
        self.start_sync("ssh-started")
    }

    /// Starts `gitctl sync` and waits until the file `started` appears.
    pub fn start_sync(&self, started: &str) -> Child {
        let child = self
            .gitctl_command(&self.root(), &["sync"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let start = Instant::now();
        while !self.path(started).exists() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "{started} did not appear"
            );
            thread::sleep(Duration::from_millis(10));
        }
        child
    }

    /// The calls made to the fake `glab`.
    pub fn glab_calls(&self) -> String {
        fs::read_to_string(self.path("glab/calls")).unwrap_or_default()
    }

    /// Sets one of the files the fake `gh` answers from.
    pub fn gh(&self, file: &str, content: &str) {
        fs::write(self.path("gh").join(file), content).unwrap();
    }

    pub fn gh_calls(&self) -> String {
        fs::read_to_string(self.path("gh/calls")).unwrap_or_default()
    }

    /// Creates a repo in `root/<path>`. It has no `origin`, which is enough to
    /// see whether sync finds it.
    pub fn repo(&self, path: &str) -> PathBuf {
        let repo = self.root().join(path);
        fs::create_dir_all(&repo).unwrap();
        self.git(&repo, &["init", "--quiet"]);
        repo
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    pub fn root(&self) -> PathBuf {
        self.path("root")
    }

    /// Applies the isolated git environment to a command.
    pub fn isolate<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        command
            .env("GIT_CONFIG_GLOBAL", self.path("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdin(Stdio::null())
    }

    pub fn git_output(&self, dir: &Path, args: &[&str]) -> Output {
        self.isolate(Command::new("git").args(args).current_dir(dir))
            .output()
            .unwrap()
    }

    /// Runs git and returns its trimmed stdout, failing the test if git fails.
    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.git_output(dir, args);
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// Runs git expecting it to fail, e.g. to leave a conflict behind.
    pub fn git_fails(&self, dir: &Path, args: &[&str]) {
        assert!(
            !self.git_output(dir, args).status.success(),
            "git {args:?} succeeded"
        );
    }

    /// A remote whose default branch is `branch`, with one commit.
    pub fn remote(&self, name: &str, branch: &str) -> Remote {
        self.remote_with_init_args(name, branch, &[])
    }

    pub fn remote_with_init_args(&self, name: &str, branch: &str, init_args: &[&str]) -> Remote {
        let path = self.path(&format!("remotes/{name}.git"));
        let pusher = self.path(&format!("pushers/{name}"));
        for (dir, bare) in [(&path, true), (&pusher, false)] {
            fs::create_dir_all(dir).unwrap();
            let mut args = vec!["init", "--quiet", "--initial-branch", branch];
            if bare {
                args.push("--bare");
            }
            args.extend(init_args);
            self.git(dir, &args);
        }
        let remote = Remote {
            path,
            pusher,
            branch: branch.to_owned(),
        };
        self.git(
            &remote.pusher,
            &["remote", "add", "origin", remote.path.to_str().unwrap()],
        );
        self.push(&remote, "other", "first\n");
        self.push(&remote, "README", "first\n");
        remote
    }

    /// Pushes a commit to `remote` that sets `file` to `content`, as someone
    /// else working on the repo would.
    pub fn push(&self, remote: &Remote, file: &str, content: &str) {
        fs::write(remote.pusher.join(file), content).unwrap();
        self.git(&remote.pusher, &["add", file]);
        self.git(
            &remote.pusher,
            &["commit", "--quiet", "-m", &format!("change {file}")],
        );
        self.git(
            &remote.pusher,
            &["push", "--quiet", "origin", &remote.branch],
        );
    }

    /// The commit the remote's default branch points at.
    pub fn remote_tip(&self, remote: &Remote) -> String {
        self.commit_of(&remote.path, &format!("refs/heads/{}", remote.branch))
    }

    /// Clones `remote` to `root/<path>`.
    pub fn clone(&self, remote: &Remote, path: &str) -> PathBuf {
        let target = self.root().join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        self.git(
            self.dir.path(),
            &[
                "clone",
                "--quiet",
                remote.path.to_str().unwrap(),
                target.to_str().unwrap(),
            ],
        );
        target
    }

    /// Makes a remote for the project `path` of `gitlab.com`, and clones it from
    /// there to `root/<folder>`.
    pub fn clone_project(&self, path: &str, folder: &str) -> Remote {
        let remote = self.remote(path, "main");
        let url = format!("git@gitlab.com:{path}.git");
        self.git(&self.root(), &["clone", "--quiet", &url, folder]);
        remote
    }

    /// Makes the fake `glab` answer with `project` when asked for the one at `path`.
    pub fn answers(&self, path: &str, project: &Value) {
        let file = format!("project-{}", path.replace('/', "-"));
        self.glab(&file, &project.to_string());
    }

    /// Commits `file` with `content` in a clone.
    pub fn commit(&self, repo: &Path, file: &str, content: &str) {
        fs::write(repo.join(file), content).unwrap();
        self.git(repo, &["add", file]);
        self.git(repo, &["commit", "--quiet", "-m", &format!("local {file}")]);
    }

    pub fn commit_of(&self, repo: &Path, reference: &str) -> String {
        self.git(repo, &["rev-parse", reference])
    }

    pub fn current_branch(&self, repo: &Path) -> String {
        self.git(repo, &["branch", "--show-current"])
    }

    /// Runs gitctl in `root/` with `args`.
    pub fn gitctl(&self, args: &[&str]) -> Run {
        self.gitctl_in(&self.root(), args)
    }

    pub fn gitctl_in(&self, dir: &Path, args: &[&str]) -> Run {
        run(self.gitctl_command(dir, args))
    }

    pub fn gitctl_command(&self, dir: &Path, args: &[&str]) -> Command {
        self.command(env!("CARGO_BIN_EXE_gitctl"), dir, args)
    }

    /// A command that finds the fake `glab` and `gh`.
    pub fn command(&self, program: &str, dir: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(dir)
            .env("PATH", path_with_fake_clis())
            .env("FAKE_GLAB", self.path("glab"))
            .env("FAKE_GH", self.path("gh"));
        self.isolate(&mut command);
        command
    }

    /// Runs gitctl in a terminal of its own, and types `answer` when it asks something,
    /// after `meanwhile`. Returns the exit code and what the terminal shows.
    #[cfg(target_os = "macos")]
    pub fn answer(&self, args: &[&str], answer: &str, meanwhile: impl FnOnce()) -> (i32, String) {
        let mut command = vec![env!("CARGO_BIN_EXE_gitctl")];
        command.extend(args);
        self.answer_to(&command, answer, meanwhile)
    }

    /// Like [`Self::answer`], for a command that runs gitctl.
    #[cfg(target_os = "macos")]
    pub fn answer_to(
        &self,
        command: &[&str],
        answer: &str,
        meanwhile: impl FnOnce(),
    ) -> (i32, String) {
        use std::io::{Read, Write};

        // `script` runs a command in a new terminal and types its input there.
        let mut all = vec!["-q", "/dev/null"];
        all.extend(command);
        let mut script = self
            .command("script", &self.root(), &all)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = script.stdin.take().unwrap();
        let mut stdout = script.stdout.take().unwrap();
        let mut shown = Vec::new();
        let mut byte = [0];
        while !shown.ends_with(b" [y/N] ") {
            let count = stdout.read(&mut byte).unwrap();
            let text = String::from_utf8_lossy(&shown);
            assert_eq!(count, 1, "it did not ask: {text}");
            shown.push(byte[0]);
        }
        meanwhile();
        stdin.write_all(answer.as_bytes()).unwrap();
        stdout.read_to_end(&mut shown).unwrap();
        let code = script.wait().unwrap().code().unwrap();
        (code, String::from_utf8(shown).unwrap())
    }

    /// Runs `gitctl -o json sync` with extra sync arguments.
    pub fn sync(&self, args: &[&str]) -> Run {
        let mut all = vec!["-o", "json", "sync"];
        all.extend(args);
        self.gitctl(&all)
    }
}

/// Runs `action` while `folder` has the permissions `mode`. `None` if they do not stop
/// this user, as for root, so there is nothing to check.
#[cfg(unix)]
pub fn with_mode<T>(folder: &Path, mode: u32, action: impl FnOnce() -> T) -> Option<T> {
    use std::os::unix::fs::PermissionsExt;

    let set_mode = |mode| fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
    set_mode(mode);
    let probe = folder.join("probe");
    let is_enforced = fs::read_dir(folder).is_err() || fs::write(&probe, "").is_err();
    let result = is_enforced.then(action);
    set_mode(0o755);
    let _ = fs::remove_file(probe);
    result
}

pub fn run(mut command: Command) -> Run {
    let output = command.output().unwrap();
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

/// A project as GitLab describes it. `path` is the full path on the host.
pub fn project(path: &str) -> Value {
    json!({
        "path_with_namespace": path,
        "archived": false,
        "ssh_url_to_repo": format!("git@gitlab.com:{path}.git"),
        "http_url_to_repo": format!("https://gitlab.com/{path}.git"),
    })
}

/// A project on `gitlab.acme.dev`, which belongs to a `group` or a `user`.
pub fn company_project(path: &str, kind: &str) -> Value {
    json!({
        "path_with_namespace": path,
        "archived": false,
        "namespace": { "kind": kind },
        "ssh_url_to_repo": format!("git@gitlab.acme.dev:{path}.git"),
        "http_url_to_repo": format!("https://gitlab.acme.dev/{path}.git"),
    })
}

pub fn archived(path: &str) -> Value {
    let mut project = project(path);
    project["archived"] = json!(true);
    project
}

/// A project whose SSH URL is not the usual one.
pub fn project_at(path: &str, ssh_url: &str) -> Value {
    let mut project = project(path);
    project["ssh_url_to_repo"] = json!(ssh_url);
    project
}

/// The names of the folders in `folder` that clones are not complete in.
pub fn unfinished_clones(folder: &Path) -> Vec<String> {
    entries(folder)
        .into_iter()
        .filter(|name| name.starts_with(".gitctl-clone-"))
        .collect()
}

pub fn entries(folder: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}
