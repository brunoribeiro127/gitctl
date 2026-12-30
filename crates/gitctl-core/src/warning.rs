//! Warnings: what the user should know about a repo besides its outcome.

/// What a warning is about. Codes are part of the output contract (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WarningCode {
    /// The host does not have it, or not for the user's login.
    Gone,
    /// The host has it under another name.
    Renamed,
    /// It is where another repo of the group belongs.
    RemoteMismatch,
    /// It is from another group or another host.
    NotListed,
    /// It is archived on the host, and not named in `include`.
    Archived,
    /// The host could not be asked about it.
    NotChecked,
}

impl WarningCode {
    /// The stable code shown to users and scripts, e.g. `renamed`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Gone => "gone",
            Self::Renamed => "renamed",
            Self::RemoteMismatch => "remote-mismatch",
            Self::NotListed => "not-listed",
            Self::Archived => "archived",
            Self::NotChecked => "not-checked",
        }
    }
}

/// A warning about one repo. It does not make a run fail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// What it is about.
    pub code: WarningCode,
    /// A human explanation.
    pub message: String,
}
