{
  description = "Development Nix flake for OpenAI Codex CLI";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, rust-overlay, ... }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems f;
      pkgsFor = system: import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
        config.allowUnfreePredicate = package:
          nixpkgs.lib.getName package == "codex-claude-agent-runtime";
      };
      claudeAgentRuntimeFor = pkgs: pkgs.callPackage ./nix/claude-agent { };

      # Read the version from the workspace Cargo.toml (the single source of
      # truth used by the release workflow).
      cargoToml = builtins.fromTOML (builtins.readFile ./codex-rs/Cargo.toml);
      cargoVersion = cargoToml.workspace.package.version;
      rustChannel = (builtins.fromTOML (builtins.readFile ./codex-rs/rust-toolchain.toml)).toolchain.channel;

      # When building from a release commit the Cargo.toml already carries the
      # real version (e.g. "0.101.0").  On the main branch it is the placeholder
      # "0.0.0", so we fall back to a dev version derived from the flake source.
      version =
        if cargoVersion != "0.0.0"
        then cargoVersion
        else "0.0.0-dev+${self.shortRev or "dirty"}";
    in
    {
      packages = forAllSystems (system:
        let
          pkgs = pkgsFor system;
          claudeAgentRuntime = claudeAgentRuntimeFor pkgs;
          claudeAgentWrapperArgs = ''
            --set-default CODEX_CLAUDE_PATH "${claudeAgentRuntime}/bin/claude" \
            --set-default CODEX_CLAUDE_NODE_PATH "${claudeAgentRuntime}/bin/node" \
            --set-default CODEX_CLAUDE_AGENT_SDK_DIR "${claudeAgentRuntime}"
          '';
          bundledShellToolManifest =
            builtins.fromJSON (builtins.readFile ./nix/bundled-shell-tools.json);
          popplerUtils = pkgs."poppler-utils";
          pythonExecutable = "${pkgs.python3}/bin/${pkgs.python3.meta.mainProgram or "python3"}";
          rustToolchain = pkgs.rust-bin.stable.${rustChannel}.minimal;
          codex-rs-base = pkgs.callPackage ./codex-rs {
            inherit version;
            rustPlatform = pkgs.makeRustPlatform {
              cargo = rustToolchain;
              rustc = rustToolchain;
            };
          };
          codex-rs-unwrapped = codex-rs-base.overrideAttrs (old: {
            env = old.env // {
              STABLE_GIT_COMMIT = self.rev or self.dirtyRev or "unknown";
            };
          });
          codex-app-server-unwrapped = pkgs.callPackage ./nix/app-server.nix {
            # Whole-repository provenance must not invalidate the independent server.
            codex-rs-unwrapped = codex-rs-base;
          };
          # Keep a deliberately small, manifest-driven toolbelt in the package
          # closure so the packaged CLI has a predictable baseline PATH.
          bundledShellToolNames =
            bundledShellToolManifest.generalPurpose
            ++ bundledShellToolManifest.pdf;
          bundledShellToolSources = {
            file = "${pkgs.file}/bin/file";
            git = "${pkgs.git}/bin/git";
            gs = "${pkgs.ghostscript_headless}/bin/gs";
            mutool = "${pkgs.mupdf}/bin/mutool";
            pdfgrep = "${pkgs.pdfgrep}/bin/pdfgrep";
            pdfimages = "${popplerUtils}/bin/pdfimages";
            pdfinfo = "${popplerUtils}/bin/pdfinfo";
            pdftocairo = "${popplerUtils}/bin/pdftocairo";
            pdftohtml = "${popplerUtils}/bin/pdftohtml";
            pdftoppm = "${popplerUtils}/bin/pdftoppm";
            pdftotext = "${popplerUtils}/bin/pdftotext";
            python = pythonExecutable;
            python3 = pythonExecutable;
            qpdf = "${pkgs.qpdf}/bin/qpdf";
            rg = "${pkgs.ripgrep}/bin/rg";
            ruby = "${pkgs.ruby}/bin/ruby";
            sqlite3 = "${pkgs.sqlite}/bin/sqlite3";
            strings = "${pkgs.binutils}/bin/strings";
            xxd = "${pkgs.xxd}/bin/xxd";
          };
          bundledShellToolbelt = pkgs.runCommand "codex-bundled-shell-toolbelt" {} ''
            mkdir -p "$out/bin"
            ${pkgs.lib.concatMapStringsSep "\n" (name: ''
              ln -s "${bundledShellToolSources.${name}}" "$out/bin/${name}"
            '') bundledShellToolNames}
          '';
          codex-dev-wrapper = pkgs.writeShellScriptBin "codex-dev" ''
            set -euo pipefail

            dir="$PWD"
            while true; do
              candidate="$dir/codex-dev"
              if [ -x "$candidate" ] && [ ! -d "$candidate" ]; then
                exec "$candidate" "$@"
              fi

              if [ "$dir" = "/" ]; then
                break
              fi

              dir=''${dir%/*}
              if [ -z "$dir" ]; then
                dir="/"
              fi
            done

            printf 'No codex-dev found, do you want to run codex (y,n)? '
            read -r answer
            case "$answer" in
              [Yy]) exec codex "$@" ;;
              [Nn]) exit 1 ;;
              *) exit 1 ;;
            esac
          '';
          codex = pkgs.symlinkJoin {
            name = "codex-${version}";
            paths = [ codex-rs-unwrapped codex-dev-wrapper ];
            nativeBuildInputs = [ pkgs.makeWrapper ];
            postBuild = ''
              wrapProgram "$out/bin/codex" \
                --prefix PATH : "${pkgs.lib.makeBinPath [ bundledShellToolbelt ]}" \
                ${claudeAgentWrapperArgs}
            '';
          };
          codex-app-server = pkgs.symlinkJoin {
            name = "codex-app-server-${codex-app-server-unwrapped.version}";
            paths = [ codex-app-server-unwrapped ];
            nativeBuildInputs = [ pkgs.makeWrapper ];
            postBuild = ''
              wrapProgram "$out/bin/codex-app-server" \
                --prefix PATH : "${pkgs.lib.makeBinPath [ bundledShellToolbelt ]}" \
                ${claudeAgentWrapperArgs}
            '';
          };
        in
        {
          codex = codex;
          codex-rs = codex;
          codex-rs-unwrapped = codex-rs-unwrapped;
          inherit codex-app-server codex-app-server-unwrapped;
          claude-agent-runtime = claudeAgentRuntime;
          default = codex;
        }
      );

      devShells = forAllSystems (system:
        let
          pkgs = pkgsFor system;
          claudeAgentRuntime = claudeAgentRuntimeFor pkgs;
          # Keep the local Bazel wrapper around for possible future use, but do
          # not pull it into the default dev shell for this fork.
          # bazel = pkgs.callPackage ./bazel.nix {
          #   inherit nixpkgs;
          #   version = "9.0.0";
          # };
          rust = pkgs.rust-bin.stable.${rustChannel}.minimal.override {
            extensions = [ "clippy" "rust-src" "rust-analyzer" "rustfmt" ];
          };
          nativeAudioLibraries = [
            pkgs.glib
            pkgs.gst_all_1.gstreamer
            pkgs.gst_all_1.gst-plugins-base
            pkgs.gst_all_1.gst-plugins-good
            pkgs.libopus
          ] ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.alsa-lib ];
        in
        {
          default = pkgs.mkShell ({
            buildInputs = [
              rust
              # Bazel is intentionally not included in the default dev shell for
              # this fork.
              # bazel
              pkgs.just
              pkgs.cargo-nextest
              pkgs.nodejs_24
              pkgs.dotslash
              pkgs.pkg-config
              pkgs.openssl
              pkgs.cmake
              pkgs.llvmPackages.clang
              pkgs.llvmPackages.libclang.lib
              pkgs.python3
              pkgs.uv
            ] ++ nativeAudioLibraries ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.libcap ];
            PKG_CONFIG_PATH = pkgs.lib.makeSearchPathOutput "dev" "lib/pkgconfig"
              ([ pkgs.openssl ] ++ nativeAudioLibraries);
            LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
            # Use clang for BoringSSL compilation (avoids GCC 15 warnings-as-errors)
            shellHook = ''
              export CC=clang
              export CXX=clang++
              export UV_CACHE_DIR="''${UV_CACHE_DIR:-$PWD/.cache/uv}"
              export CODEX_CLAUDE_PATH="''${CODEX_CLAUDE_PATH:-${claudeAgentRuntime}/bin/claude}"
              export CODEX_CLAUDE_NODE_PATH="''${CODEX_CLAUDE_NODE_PATH:-${claudeAgentRuntime}/bin/node}"
              export CODEX_CLAUDE_AGENT_SDK_DIR="''${CODEX_CLAUDE_AGENT_SDK_DIR:-${claudeAgentRuntime}}"
            '';
          } // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            # Resolve Ruff after uv has selected the project's locked environment.
            # Invoke its ELF interpreter explicitly; PyPI wheels use an FHS path
            # that points to NixOS's stub loader instead of glibc.
            CODEX_RUFF_WRAPPER = pkgs.writeShellScript "codex-ruff" ''
              set -euo pipefail
              exec ${pkgs.stdenv.cc.bintools.dynamicLinker} \
                --library-path "${pkgs.lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib pkgs.glibc ]}" \
                "$@"
            '';
          });
        }
      );
    };
}
