//! Finding edits that `git status` does not show, because the user told git to not look
//! at the file, with `git update-index --skip-worktree` or `--assume-unchanged`.

use std::fs;

use super::PER_COMMAND;
use super::local_work::{Reader, Step};

/// A file that git does not look at.
#[derive(Debug, PartialEq, Eq)]
struct UnseenFile<'a> {
    path: &'a str,
    /// The ID of the content that git has for it.
    object: &'a str,
}

impl Reader<'_> {
    /// How many of the files that git does not look at have edits. A missing one has
    /// nothing to lose: a sparse checkout leaves out files in this way.
    pub(super) fn count_unseen_edits(&self) -> Step<usize> {
        let output = self.run(&["ls-files", "-v", "--stage", "-z"])?;
        let mut edits = 0;
        let mut to_compare = Vec::new();
        for file in parse_unseen_files(&output) {
            match fs::symlink_metadata(self.folder.join(file.path)) {
                Ok(data) if data.is_file() => to_compare.push(file),
                // Such as a symbolic link, which git would follow. It is not worth more
                // work to find out if it was edited.
                Ok(_) => edits += 1,
                Err(_) => {}
            }
        }
        for files in to_compare.chunks(PER_COMMAND) {
            let mut args = vec!["hash-object", "--"];
            args.extend(files.iter().map(|file| file.path));
            let objects = self.run(&args)?;
            let mut objects = objects.lines();
            edits += files
                .iter()
                .filter(|file| objects.next() != Some(file.object))
                .count();
        }
        Ok(edits)
    }
}

/// Reads `git ls-files -v --stage -z`, with entries such as `S 100644 12ab 0<tab>path`.
/// The first letter is `S` with `--skip-worktree`, and small with `--assume-unchanged`.
fn parse_unseen_files(output: &str) -> Vec<UnseenFile<'_>> {
    output
        .split('\0')
        .filter(|entry| entry.starts_with(|tag: char| tag == 'S' || tag.is_ascii_lowercase()))
        .filter_map(|entry| {
            let (data, path) = entry.split_once('\t')?;
            let object = data.split(' ').nth(2)?;
            Some(UnseenFile { path, object })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_that_git_does_not_look_at_are_read() {
        let output = "H 100644 aa 0\tseen\0S 100644 bb 0\ta file\0h 100644 cc 0\tassumed\0\
                      s 100644 dd 0\tboth\0M 100644 ee 1\tconflict\0";
        let expected = [("a file", "bb"), ("assumed", "cc"), ("both", "dd")]
            .map(|(path, object)| UnseenFile { path, object });
        assert_eq!(parse_unseen_files(output), expected);
    }
}
