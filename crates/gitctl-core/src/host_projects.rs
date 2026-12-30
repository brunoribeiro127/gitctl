//! Where the repos of the host go in a root, and which of them are there. Sync
//! and list both go by this, so what list calls missing is what sync clones.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use crate::discover::LocalRepo;
use crate::git::Git;
use crate::glob::RepoFilter;
use crate::parallel::in_parallel;
use crate::provider::{self, ListError, Project, ProjectList, Protocol};
use crate::remote_url::{self, RemoteId, Rewrites};
use crate::repo_path::{RepoPath, without_group};
use crate::source::{Group, Source};

/// The group, or the whole host without one, as the host listed it.
pub(crate) struct ListedSource<'a> {
    group: Option<&'a Group>,
    listing: ProjectList,
    protocol: Protocol,
}

impl<'a> ListedSource<'a> {
    /// Asks the host.
    pub(crate) fn ask(source: &'a Source) -> Result<Self, ListError> {
        let provider = provider::provider_for(source.provider);
        Ok(Self {
            group: source.group.as_ref(),
            listing: provider::list(&*provider, source)?,
            protocol: provider::protocol(&*provider, source)?,
        })
    }
}

/// The state of a project of the host in the root: the first that applies.
#[derive(Debug)]
pub(crate) enum ProjectState {
    /// The config leaves it out.
    Excluded { on_disk: bool },
    /// What the host sent for it is not safe to use. Holds why. An archived
    /// project that is not named is not used, so it is not refused either.
    Refused(String),
    /// At its path.
    OnDisk { archived: bool },
    /// Archived, and not named in `include`, so it is not cloned.
    Archived,
    /// In another folder of the root, which it holds.
    Elsewhere(String),
    /// None of these, so it is to be cloned.
    Missing(RepoToClone),
}

/// A project of the group that is not on disk, checked and ready to clone.
#[derive(Debug)]
pub(crate) struct RepoToClone {
    pub(crate) path: RepoPath,
    /// The URL to clone, already checked.
    pub(crate) url: String,
    /// What names the same repo, over any protocol.
    ids: [RemoteId; 2],
}

impl RepoToClone {
    /// Where one of the clones in `origins` already has it.
    fn found_in<'a>(&self, origins: &'a HashMap<RemoteId, String>) -> Option<&'a str> {
        self.ids
            .iter()
            .find_map(|id| origins.get(id))
            .map(String::as_str)
    }
}

/// Finds the state in `root` of each listed project that the run selects, by its
/// path there. `repos` are all the repos in the root, and `jobs` how many of them are
/// read at the same time.
///
/// A project that is not in the group, which is refused, has its full path.
pub(crate) fn compare_with_host(
    git: &dyn Git,
    root: &Path,
    repos: &[LocalRepo],
    listed: ListedSource<'_>,
    filter: &RepoFilter,
    jobs: usize,
) -> BTreeMap<String, ProjectState> {
    let on_disk: HashSet<&str> = repos.iter().map(|repo| &*repo.relative_path).collect();
    let rewrites = rewrites(git, root);
    let mut projects = BTreeMap::new();
    for project in listed.listing.projects {
        let path = match listed.group {
            Some(group) => without_group(&project.path, group)
                .ok_or_else(|| format!("its path is not in {group}")),
            // Paths keep the group, since two can have a repo of the same name.
            None => Ok(project.path.as_str()),
        };
        let name = path.as_deref().unwrap_or(&project.path).to_owned();
        if !filter.in_run.selects(&name) {
            continue;
        }
        let archived = project.archived;
        let on_disk = on_disk.contains(&*name);
        let state = if !filter.in_root.selects(&name) {
            ProjectState::Excluded { on_disk }
        } else if archived && !filter.names(&name) {
            if on_disk {
                ProjectState::OnDisk { archived }
            } else {
                ProjectState::Archived
            }
        } else {
            match path.and_then(|path| check(path, &project, listed.protocol, &rewrites)) {
                Err(reason) => ProjectState::Refused(reason),
                Ok(_) if on_disk => ProjectState::OnDisk { archived },
                Ok(repo) => ProjectState::Missing(repo),
            }
        };
        projects.insert(name, state);
    }
    find_elsewhere(git, repos, jobs, &mut projects);
    projects
}

/// Finds the missing projects that are cloned in another folder.
fn find_elsewhere(
    git: &dyn Git,
    repos: &[LocalRepo],
    jobs: usize,
    projects: &mut BTreeMap<String, ProjectState>,
) {
    // Reading every repo takes a while, so only when it is of use.
    if !projects
        .values()
        .any(|state| matches!(state, ProjectState::Missing(_)))
    {
        return;
    }
    let origins = origins(git, repos, jobs);
    for state in projects.values_mut() {
        if let ProjectState::Missing(repo) = state
            && let Some(place) = repo.found_in(&origins)
        {
            *state = ProjectState::Elsewhere(place.to_owned());
        }
    }
}

/// A path from the host as it is shown in a terminal, since it can hold anything.
pub(crate) fn printable(path: &str) -> String {
    path.replace(char::is_control, "?")
}

/// Checks what the host sent for a project (P-11).
fn check(
    path: &str,
    project: &Project,
    protocol: Protocol,
    rewrites: &Rewrites,
) -> Result<RepoToClone, String> {
    let url = match protocol {
        Protocol::Ssh => &project.ssh_url,
        Protocol::Https => &project.https_url,
    };
    let path = RepoPath::new(path)?;
    remote_url::check(url, protocol)?;
    Ok(RepoToClone {
        path,
        url: url.clone(),
        ids: [&project.ssh_url, &project.https_url].map(|url| RemoteId::of(&rewrites.apply(url))),
    })
}

/// The user's `insteadOf` rules. None if they cannot be read: `git` then fails
/// to clone as well, and says why.
fn rewrites(git: &dyn Git, root: &Path) -> Rewrites {
    git.run(root, &Rewrites::COMMAND).map_or_else(
        |_| Rewrites::default(),
        |output| Rewrites::parse(&output.stdout),
    )
}

/// Where each `origin` is cloned. The first path wins if there are several.
fn origins(git: &dyn Git, repos: &[LocalRepo], jobs: usize) -> HashMap<RemoteId, String> {
    let ids = in_parallel(repos, jobs, |repo| {
        // A repo without an `origin` is a clone of nothing.
        git.run(&repo.path, &["remote", "get-url", "origin"])
            .ok()
            .filter(|output| output.success)
            .map(|output| RemoteId::of(output.stdout.trim()))
    });
    let mut origins = HashMap::new();
    for (id, repo) in ids.into_iter().zip(repos) {
        if let Some(id) = id {
            origins
                .entry(id)
                .or_insert_with(|| repo.relative_path.clone());
        }
    }
    origins
}
