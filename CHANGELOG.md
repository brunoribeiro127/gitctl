## [0.1.0] - 2026-12-31

### 🚀 Features

- *(sync)* Add the sync engine
- *(roots)* Add init and sync the whole root
- *(sync)* Clone the missing repos of the group
- *(github)* Support GitHub organizations and accounts
- Support a whole host as the source of a root
- Add status and list
- *(config)* Replace the list of sources with one [source]
- Add exec
- *(init)* Write every repo to include
- Warn about repos that do not match the host
- Delete merged local branches with prune
- Check the setup and repair renamed repos with doctor
- Remove clones that are no longer needed with clean
- Log in to the host of a root with auth
- Show and edit the config of a root

### 🐛 Bug Fixes

- Let git clean up on Windows, and run nearly all tests there
