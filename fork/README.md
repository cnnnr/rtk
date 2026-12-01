# Fork install

This fork adds two things on top of upstream rtk: a capped `rtk grep`/`rtk rg` layout that prints each
file's path once, and a `path-fold` method that folds the directory shared by a run of path-first lines in
any Bash output (`git ls-files`, `du -a`, file lists, ...).

One command installs the binary from the rolling `fork-latest` release, writes `fork/pipeline.toml` into
rtk's config directory, and registers the Claude Code hooks (`rtk init -g --auto-patch`). Restart Claude
Code afterwards.

macOS / Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/cnnnr/rtk/refs/heads/develop/fork/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/cnnnr/rtk/refs/heads/develop/fork/install.ps1 | iex
```

Options: `RTK_SKIP_SETUP=1` installs only the binary, `RTK_VERSION=<tag>` pins a release,
`RTK_INSTALL_DIR=<dir>` changes the install folder. An existing `pipeline.toml` without a path-fold rule is
left alone. The release is built by `.github/workflows/fork-release.yml` (run by hand from the Actions tab or `gh workflow run fork-release.yml`).
