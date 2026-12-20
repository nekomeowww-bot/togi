{
  description = "github:togi-lang/togi";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    { nixpkgs, fenix, ... }:
    let
      systems = [
        "x86_64-linux"
        "x86_64-darwin"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f system);
    in
    {
      devShells = forAllSystems (
        system:
        let
          pkgs = import nixpkgs { inherit system; };
          rust = fenix.packages.${system}.fromToolchainFile {
            file = ./rust-toolchain.toml;
            sha256 = "sha256-g4IRGaswD2lnu3POfqmHlVmEA9/e5KwTKvcfWJi4b30=";
          };

          # Reuses the machine's own VS Code: inside this dev shell (and
          # only here), `code` also loads the in-repo Togi extension via
          # --extensionDevelopmentPath. No global install, no system
          # configuration change; the extension bundle and `sumu` are
          # built on demand. Outside a togi checkout the shim is a
          # transparent pass-through to the next `code` on PATH.
          togiCodeShim = pkgs.writeShellScriptBin "code" ''
            real_code=""
            while IFS= read -r dir; do
              if [ "$dir" != "$(dirname "$0")" ] && [ -x "$dir/code" ]; then
                real_code="$dir/code"
                break
              fi
            done <<< "$(printf '%s' "$PATH" | tr ':' '\n')"
            if [ -z "$real_code" ]; then
              echo "code: no other VS Code executable found on PATH" >&2
              exit 127
            fi

            root="$PWD"
            while [ "$root" != "/" ] && [ ! -f "$root/packages/vscode/package.json" ]; do
              root="$(dirname "$root")"
            done
            if [ ! -f "$root/packages/vscode/package.json" ]; then
              exec "$real_code" "$@"
            fi

            case " $* " in
              *" --version "* | *" --help "*) exec "$real_code" "$@" ;;
            esac

            dist="$root/packages/vscode/dist/extension.mjs"
            stale=0
            if [ ! -f "$dist" ]; then
              stale=1
            else
              for f in "$root"/packages/vscode/src/*.ts; do
                [ "$f" -nt "$dist" ] && stale=1
              done
            fi
            if [ "$stale" = 1 ]; then
              (cd "$root" && pnpm --filter ./packages/vscode build >/dev/null 2>&1) \
                || echo "code: warning: failed to build the togi extension; launching anyway" >&2
            fi

            if [ ! -x "$root/target/debug/sumu" ]; then
              (cd "$root" && cargo build -p sumu_cli >/dev/null 2>&1) \
                || echo "code: warning: failed to build sumu; the language server may be unavailable" >&2
            fi

            exec "$real_code" --extensionDevelopmentPath="$root/packages/vscode" "$@"
          '';
        in
        {
          default = pkgs.mkShell {
            nativeBuildInputs = [
              togiCodeShim
            ]
            ++ (with pkgs; [
              rust
              nodejs
              pnpm
              just
              cargo-nextest
              z3
              lean4
            ]);
          };
        }
      );
    };
}
