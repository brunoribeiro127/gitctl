//! Where the repos of the host go in a root, which of them are there, and which
//! repos in the root do not match the host. Sync and list both go by this, so what
//! list calls missing is what sync clones.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use crate::discover::LocalRepo;
use crate::git::Git;
use crate::glob::RepoFilter;
use crate::parallel::in_parallel;
use crate::provider::{self, ListError, Project, ProjectList, Protocol, Provider};
use crate::remote_url::{self, Origin, RemoteId, Rewrites};
use crate::repo_path::{RepoPath, without_group};
use crate::source::Source;
use crate::warning::{Warning, WarningCode};

/// The group, or the whole host without one, as the host listed it.
pub(crate) struct ListedSource<'a> {
    source: &'a Source,
    provider: Box<dyn Provider + Sync>,
    listing: ProjectList,
    protocol: Protocol,
}

impl<'a> ListedSource<'a> {
    /// Asks the host.
    pub(crate) fn ask(source: &'a Source) -> Result<Self, ListError> {
        let provider = provider::provider_for(source.provider);
        Ok(Self {
            source,
            listing: provider::list(&*provider, source)?,
            protocol: provider::protocol(&*provider, source)?,
            provider,
        })
    }

    /// How many repos the root has on the host, without the archived ones.
    pub(crate) fn repo_count(&self) -> usize {
        self.listing.repo_count()
    }

    /// The protocol and URL that one of the projects is cloned with, to try whether git
    /// can read it.
    pub(crate) fn url_to_try(&self) -> Option<(Protocol, &str)> {
        self.listing
            .projects
            .iter()
            .map(|project| project.url(self.protocol))
            .find(|url| remote_url::check(url, self.protocol).is_ok())
            .map(|url| (self.protocol, url))
    }

    /// The path of a project in the root, or why it has none.
    fn path_in_root<'p>(&self, project: &'p Project) -> Result<&'p str, String> {
        match &self.source.group {
            Some(group) => without_group(&project.path, group)
                .ok_or_else(|| format!("its path is not in {group}")),
            // Paths keep the group, since two can have a repo of the same name.
            None => Ok(&project.path),
        }
    }

    /// What a project is called in results: its path in the root. One that is not
    /// in the group, which is refused, has its full path.
    fn name<'p>(&self, project: &'p Project) -> &'p str {
        self.path_in_root(project).unwrap_or(&project.path)
    }
}

/// A root compared with what its host has.
pub(crate) struct Comparison {
    /// The state of each listed project that the run selects, by its path in the
    /// root.
    pub(crate) projects: BTreeMap<String, ProjectState>,
    /// Each repo on disk, by its path in the root.
    pub(crate) clones: HashMap<String, CloneState>,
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
    /// In another folder of the root.
    Elsewhere(Place),
    /// None of these, so it is to be cloned.
    Missing(RepoToClone),
}

/// The folder of the root where a project is, if not at its path.
#[derive(Clone, Debug)]
pub(crate) struct Place {
    pub(crate) path: String,
    /// Whether the clone still has the old name of the project as its `origin`.
    pub(crate) has_old_name: bool,
}

/// A project of the group that is not on disk, checked and ready to clone.
#[derive(Debug)]
pub(crate) struct RepoToClone {
    pub(crate) path: RepoPath,
    /// The URL to clone, already checked.
    pub(crate) url: String,
}

/// How a repo on disk relates to what the host has.
#[derive(Debug, Default)]
pub(crate) struct CloneState {
    /// Whether it is a clone of a listed project, by its current or an old name.
    pub(crate) is_listed: bool,
    /// Whether it has an `origin` that can be read.
    pub(crate) has_origin: bool,
    /// What the user should know about it: the first that applies.
    pub(crate) warning: Option<Warning>,
    /// How to make it match, if its `origin` tells which project of the root it is.
    pub(crate) correction: Option<Correction>,
}

/// Where a clone belongs, and what its `origin` should be.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Correction {
    /// The path of its project in the root, as the host sent it. It can be there already.
    pub(crate) path: String,
    /// The new name of the project, if `origin` has an old one.
    pub(crate) renamed: Option<NewName>,
}

/// Full paths on the host.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NewName {
    /// In lowercase.
    pub(crate) old: String,
    /// As the host sent it.
    pub(crate) new: String,
}

/// Compares `root` with what the host listed. `repos` are all the repos in the
/// root, and `jobs` how many of them are worked on at the same time.
pub(crate) fn compare_with_host(
    git: &dyn Git,
    root: &Path,
    repos: &[LocalRepo],
    listed: &ListedSource<'_>,
    filter: &RepoFilter,
    jobs: usize,
) -> Comparison {
    let on_disk: HashSet<&str> = repos.iter().map(|repo| &*repo.relative_path).collect();
    let mut projects = BTreeMap::new();
    for project in &listed.listing.projects {
        let name = listed.name(project);
        if filter.in_run.selects(name) {
            let state = state_of(project, listed, filter, on_disk.contains(name));
            projects.insert(name.to_owned(), state);
        }
    }

    let any_missing = projects
        .values()
        .any(|state| matches!(state, ProjectState::Missing(_)));
    let index = Index::new(listed, &rewrites(git, root));
    let matches = in_parallel(repos, jobs, |repo| {
        // One that is left out only matters if it could be cloned again.
        let ask = any_missing || filter.selects(&repo.relative_path);
        index.find(Origin::read(git, &repo.path), &repo.relative_path, ask)
    });

    let places = places(repos, &matches);
    for (name, state) in &mut projects {
        if let ProjectState::Missing(_) = state
            && let Some(place) = places.get(name.as_str())
        {
            *state = ProjectState::Elsewhere(place.clone());
        }
    }
    let clones = repos
        .iter()
        .zip(&matches)
        .map(|(repo, found)| {
            let path = &repo.relative_path;
            let state = CloneState {
                is_listed: found.project().is_some(),
                has_origin: !matches!(found, Match::NoOrigin),
                warning: index.warning(found, path, filter),
                correction: index.correction(found, path),
            };
            (path.clone(), state)
        })
        .collect();
    Comparison { projects, clones }
}

fn state_of(
    project: &Project,
    listed: &ListedSource<'_>,
    filter: &RepoFilter,
    on_disk: bool,
) -> ProjectState {
    let archived = project.archived;
    let name = listed.name(project);
    if !filter.in_root.selects(name) {
        return ProjectState::Excluded { on_disk };
    }
    if archived && !filter.names(name) {
        return if on_disk {
            ProjectState::OnDisk { archived }
        } else {
            ProjectState::Archived
        };
    }
    match listed
        .path_in_root(project)
        .and_then(|path| check(path, project, listed.protocol))
    {
        Err(reason) => ProjectState::Refused(reason),
        Ok(_) if on_disk => ProjectState::OnDisk { archived },
        Ok(repo) => ProjectState::Missing(repo),
    }
}

/// A listed project, with its name in results.
#[derive(Clone, Copy)]
struct Listed<'a> {
    project: &'a Project,
    name: &'a str,
}

/// What a repo on disk is a clone of.
enum Match<'a> {
    /// Nothing: it has no `origin`.
    NoOrigin,
    /// A listed project.
    Project(Listed<'a>),
    /// A repo that the host has under a new name, which may be a listed project.
    Renamed {
        origin: RemoteId,
        new_path: String,
        project: Option<Listed<'a>>,
    },
    /// A repo that the host does not find.
    Gone,
    /// A repo from elsewhere.
    Outside(RemoteId),
    /// A repo that the host could not be asked about. Holds why.
    NotChecked(RemoteId, String),
    /// A repo that is not listed, and left out of the run, so the host was not
    /// asked about it.
    NotAsked,
}

impl<'a> Match<'a> {
    fn project(&self) -> Option<Listed<'a>> {
        match self {
            Self::Project(project) => Some(*project),
            Self::Renamed { project, .. } => *project,
            _ => None,
        }
    }
}

/// The listed projects by what can tell that a clone is one of them.
struct Index<'a> {
    listed: &'a ListedSource<'a>,
    by_url: HashMap<RemoteId, Listed<'a>>,
    /// By full path on the host, in lowercase since hosts ignore case.
    by_path: HashMap<String, Listed<'a>>,
    by_name: HashMap<&'a str, Listed<'a>>,
    /// The names of the host in URLs. The one for SSH can be different.
    hosts: HashSet<String>,
}

impl<'a> Index<'a> {
    fn new(listed: &'a ListedSource<'a>, rewrites: &Rewrites) -> Self {
        let mut index = Self {
            listed,
            by_url: HashMap::new(),
            by_path: HashMap::new(),
            by_name: HashMap::new(),
            hosts: HashSet::from([listed.source.host.name().to_owned()]),
        };
        for project in &listed.listing.projects {
            let name = listed.name(project);
            let entry = Listed { project, name };
            for url in [&project.ssh_url, &project.https_url] {
                let id = RemoteId::of(url);
                // Not a URL of a host, so it is refused when it is to be cloned.
                if id.host().is_empty() {
                    continue;
                }
                index.hosts.insert(id.host().to_owned());
                index.by_url.insert(id, entry);
                index
                    .by_url
                    .insert(RemoteId::of(&rewrites.apply(url)), entry);
            }
            index
                .by_path
                .insert(project.path.to_ascii_lowercase(), entry);
            index.by_name.insert(name, entry);
        }
        index
    }

    /// Finds what the repo at `path` in the root is a clone of, by its `origin`.
    /// Asks the host about one that is not listed, if `ask`.
    fn find(&self, origin: Option<Origin>, path: &str, ask: bool) -> Match<'a> {
        let Some(origin) = origin else {
            return Match::NoOrigin;
        };
        let ids = [&origin.used, &origin.written];
        if let Some(project) = ids.iter().find_map(|id| self.by_url.get(id)) {
            return Match::Project(*project);
        }
        // The host in the URL can be an alias from the SSH config.
        if let Some(expected) = self.by_name.get(path)
            && ids
                .iter()
                .any(|id| id.path().eq_ignore_ascii_case(&expected.project.path))
        {
            return Match::Project(*expected);
        }
        let Some(id) = ids.into_iter().find(|id| self.hosts.contains(id.host())) else {
            return Match::Outside(origin.written);
        };
        if !ask {
            return Match::NotAsked;
        }
        match self
            .listed
            .provider
            .find(&self.listed.source.host, id.path())
        {
            Err(reason) => Match::NotChecked(id.clone(), reason),
            Ok(None) => Match::Gone,
            Ok(Some(now)) if now.eq_ignore_ascii_case(id.path()) => Match::Outside(id.clone()),
            Ok(Some(now)) => Match::Renamed {
                origin: id.clone(),
                project: self.by_path.get(&now.to_ascii_lowercase()).copied(),
                new_path: now,
            },
        }
    }

    /// How to make the repo at `path` match the host, if that is clear.
    fn correction(&self, found: &Match<'_>, path: &str) -> Option<Correction> {
        match found {
            Match::Renamed {
                origin,
                new_path,
                project: Some(project),
            } => Some(Correction {
                path: project.name.to_owned(),
                renamed: Some(NewName {
                    old: origin.path().to_owned(),
                    new: new_path.clone(),
                }),
            }),
            // Where another project belongs. Elsewhere, the user may want it there.
            Match::Project(project) if project.name != path && self.by_name.contains_key(path) => {
                Some(Correction {
                    path: project.name.to_owned(),
                    renamed: None,
                })
            }
            _ => None,
        }
    }

    /// The first warning of spec 009 that applies to the repo at `path`.
    fn warning(&self, found: &Match<'_>, path: &str, filter: &RepoFilter) -> Option<Warning> {
        let source = self.listed.source;
        let host = &source.host;
        let expected = self.by_name.get(path);
        let mismatch = |origin: &dyn std::fmt::Display| {
            expected.map(|expected| {
                let path = printable(&expected.project.path);
                let message = format!("its origin is {origin}, expected {host}/{path}");
                (WarningCode::RemoteMismatch, message)
            })
        };
        let (code, message) = match found {
            Match::NoOrigin | Match::NotAsked => return None,
            Match::Gone => (
                WarningCode::Gone,
                "deleted on the host, or your login cannot see it".to_owned(),
            ),
            Match::Renamed {
                origin,
                new_path,
                project,
            } => {
                let new_name = project.map_or(new_path.as_str(), |project| project.name);
                let message = if new_name == path {
                    format!("its origin still has the old name, {origin}")
                } else {
                    format!("renamed to {} on the host", printable(new_name))
                };
                (WarningCode::Renamed, message)
            }
            Match::Project(project) => {
                if expected.is_some_and(|expected| expected.name != project.name) {
                    let origin = format!("{host}/{}", printable(&project.project.path));
                    mismatch(&origin)?
                } else if project.project.archived
                    && !filter.names(path)
                    && !filter.names(project.name)
                {
                    (WarningCode::Archived, ARCHIVED.to_owned())
                } else {
                    return None;
                }
            }
            Match::Outside(origin) => mismatch(origin).unwrap_or_else(|| {
                let place = match &source.group {
                    Some(group) => group.to_string(),
                    None => format!("a group of {host}"),
                };
                let message = format!("not in {place}, its origin is {origin}");
                (WarningCode::NotListed, message)
            }),
            Match::NotChecked(origin, reason) => mismatch(origin).unwrap_or_else(|| {
                let message = format!("could not ask {host} about it: {reason}");
                (WarningCode::NotChecked, message)
            }),
        };
        Some(Warning { code, message })
    }
}

/// What to say about a clone of an archived project.
pub(crate) const ARCHIVED: &str = "archived on the host";

/// Where each project is cloned, by its name. The first clone wins if there are
/// several, and one with the current name of the project over one with an old one.
fn places<'a>(repos: &[LocalRepo], matches: &[Match<'a>]) -> HashMap<&'a str, Place> {
    let mut places = HashMap::new();
    for old_names in [false, true] {
        for (repo, found) in repos.iter().zip(matches) {
            let has_old_name = matches!(found, Match::Renamed { .. });
            if has_old_name == old_names
                && let Some(project) = found.project()
            {
                places.entry(project.name).or_insert_with(|| Place {
                    path: repo.relative_path.clone(),
                    has_old_name,
                });
            }
        }
    }
    places
}

/// A path from the host as it is shown in a terminal, since it can hold anything.
pub(crate) fn printable(path: &str) -> String {
    path.replace(char::is_control, "?")
}

/// Checks what the host sent for a project (P-11).
fn check(path: &str, project: &Project, protocol: Protocol) -> Result<RepoToClone, String> {
    let url = project.url(protocol);
    let path = RepoPath::new(path)?;
    remote_url::check(url, protocol)?;
    Ok(RepoToClone {
        path,
        url: url.to_owned(),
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
