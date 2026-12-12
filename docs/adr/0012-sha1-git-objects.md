# The repository uses SHA-1 git objects

The repository was created with SHA-256 object format and converted to SHA-1, because Nix's libgit2 cannot open SHA-256 repositories, which broke `nix develop` and direnv. Do not switch back to SHA-256 until the Nix and Git tooling we rely on supports it.
