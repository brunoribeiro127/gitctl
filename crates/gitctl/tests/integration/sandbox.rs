//! Real git repos in a temporary folder, for the tests of commands that work with
//! repos: a bare repo plays the git host, a clone of it pushes new commits there,
//! and clones below `root/` are what gitctl works with. git runs with an empty
//! global config, so the user's own setup never leaks in.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::common::{CONFIG, github_account, path_with_fake_clis};
use crate::terminal::Terminal;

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

impl Remote {
    /// The `origin` of [`Self::pusher`]. With slashes also on Windows, as git writes
    /// backslashes to its config in another way.
    fn url(&self) -> String {
        self.path.to_str().unwrap().replace('\\', "/")
    }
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
        self.start(&["sync"], started)
    }

    /// Starts gitctl in `root/` with `args`, and waits until the file `started` appears.
    /// It can be stopped with [`send_signal`].
    pub fn start(&self, args: &[&str], started: &str) -> Child {
        let mut command = self.gitctl_command(&self.root(), args);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;

            // Without a group of its own, the signal would stop the tests too.
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            command.creation_flags(CREATE_NEW_PROCESS_GROUP);
        }
        let child = command.spawn().unwrap();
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
    ///
    /// Making one takes 9 git commands, and starting them was about a third of the time of all
    /// tests. So the usual one is made once and kept in memory, and every test gets a copy.
    pub fn remote(&self, name: &str, branch: &str) -> Remote {
        static USUAL: OnceLock<(String, Folder, Folder)> = OnceLock::new();
        if branch != "main" {
            return self.remote_with_init_args(name, branch, &[]);
        }
        let (url, path, pusher) = USUAL.get_or_init(|| {
            let sandbox = Self::new();
            let remote = sandbox.remote_with_init_args("usual", "main", &[]);
            (
                remote.url(),
                read_folder(&remote.path),
                read_folder(&remote.pusher),
            )
        });
        let remote = self.remote_paths(name, branch);
        write_folder(&remote.path, path);
        write_folder(&remote.pusher, pusher);
        // Otherwise the copy would push to the remote it was copied from.
        let config = remote.pusher.join(".git/config");
        let text = fs::read_to_string(&config).unwrap();
        assert!(text.contains(url), "{text}");
        fs::write(&config, text.replace(url, &remote.url())).unwrap();
        remote
    }

    fn remote_paths(&self, name: &str, branch: &str) -> Remote {
        Remote {
            path: self.path(&format!("remotes/{name}.git")),
            pusher: self.path(&format!("pushers/{name}")),
            branch: branch.to_owned(),
        }
    }

    pub fn remote_with_init_args(&self, name: &str, branch: &str, init_args: &[&str]) -> Remote {
        let remote = self.remote_paths(name, branch);
        for (dir, bare) in [(&remote.path, true), (&remote.pusher, false)] {
            fs::create_dir_all(dir).unwrap();
            // Without a template there are no sample hooks, which would only be more to copy.
            let mut args = vec!["init", "--quiet", "--template=", "--initial-branch", branch];
            if bare {
                args.push("--bare");
            }
            args.extend(init_args);
            self.git(dir, &args);
        }
        self.git(&remote.pusher, &["remote", "add", "origin", &remote.url()]);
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

    /// Runs gitctl in a terminal of its own, see [`Terminal::answer`].
    pub fn answer(&self, args: &[&str], answer: &str, meanwhile: impl FnOnce()) -> (u32, String) {
        Terminal::start(&self.gitctl_command(&self.root(), args)).answer(answer, meanwhile)
    }

    /// Runs `gitctl -o json sync` with extra sync arguments.
    pub fn sync(&self, args: &[&str]) -> Run {
        let mut all = vec!["-o", "json", "sync"];
        all.extend(args);
        self.gitctl(&all)
    }
}

/// What is in a folder: each file with its content, and each folder before what is in it.
type Folder = Vec<(PathBuf, Option<Vec<u8>>)>;

fn read_folder(folder: &Path) -> Folder {
    let mut content = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = PathBuf::from(path.file_name().unwrap());
        if path.is_dir() {
            let inside = read_folder(&path);
            content.push((name.clone(), None));
            content.extend(
                inside
                    .into_iter()
                    .map(|(path, file)| (name.join(path), file)),
            );
        } else {
            content.push((name, Some(fs::read(&path).unwrap())));
        }
    }
    content
}

fn write_folder(folder: &Path, content: &Folder) {
    fs::create_dir_all(folder).unwrap();
    for (path, file) in content {
        let path = folder.join(path);
        match file {
            Some(file) => fs::write(path, file).unwrap(),
            None => fs::create_dir(path).unwrap(),
        }
    }
}

/// The signals that ask a program to stop. On Windows, Ctrl-C cannot be sent to only one
/// program, but Ctrl-Break can, and gitctl handles both in the same way.
#[cfg(unix)]
pub const STOP_SIGNALS: &[&str] = &["INT", "TERM"];
#[cfg(windows)]
pub const STOP_SIGNALS: &[&str] = &["BREAK"];

/// Sends one of the [`STOP_SIGNALS`] to a program that [`Sandbox::start`] started.
#[cfg(unix)]
pub fn send_signal(signal: &str, program: &Child) {
    let args = [format!("-{signal}"), program.id().to_string()];
    let status = Command::new("kill").args(args).status().unwrap();
    assert!(status.success());
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "GenerateConsoleCtrlEvent is a system call that takes no pointers"
)]
pub fn send_signal(_signal: &str, program: &Child) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GenerateConsoleCtrlEvent(event: u32, process_group: u32) -> i32;
    }

    const CTRL_BREAK_EVENT: u32 = 1;
    // SAFETY: it only reads its two integer arguments. The group has the ID of the program
    // that it was made for.
    let is_sent = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, program.id()) } != 0;
    assert!(is_sent, "{}", std::io::Error::last_os_error());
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
