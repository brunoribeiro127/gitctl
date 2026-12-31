# Shell completion and manual pages

## Shell completion

`gitctl completions <shell>` prints the completion script for a shell. To
turn completion on, add the line for your shell to its startup file:

| Shell | Startup file | Line |
|-------|--------------|------|
| Bash | `~/.bashrc` | `source <(gitctl completions bash)` |
| Zsh | `~/.zshrc` | `source <(gitctl completions zsh)` |
| Fish | `~/.config/fish/config.fish` | `gitctl completions fish \| source` |
| Elvish | `~/.config/elvish/rc.elv` | `eval (gitctl completions elvish \| slurp)` |
| PowerShell | `$PROFILE` | `gitctl completions powershell \| Out-String \| Invoke-Expression` |

The line loads the script each time the shell starts, so completion stays in
step with the installed version.

## Manual pages

`gitctl man` prints the manual page of gitctl, and `gitctl man sync` the page
of `gitctl sync`. For a command with two words, give both: `gitctl man auth login`. To
read one:

```console
$ gitctl man sync | man -l -
```

On macOS, use `gitctl man sync | mandoc -a` instead.
