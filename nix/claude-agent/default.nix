{
  lib,
  fetchurl,
  importNpmLock,
  makeWrapper,
  nodejs_24,
  runCommand,
  stdenv,
  zstd,
}:
let
  nodejs = nodejs_24;
  release = lib.importJSON ./claude-code.json;
  inherit (release) version;
  host = stdenv.hostPlatform;
  platform = "${host.node.platform}-${host.node.arch}";
  archive = fetchurl {
    url = "https://downloads.claude.ai/claude-code-releases/${version}/${platform}/claude.zst";
    sha256 = release.checksums.${host.system};
  };
  sdkLock = lib.importJSON ./package-lock.json;
  sdk = importNpmLock.buildNodeModules {
    npmRoot = ./.;
    # Codex supplies the pinned Claude executable. The SDK's optional native downloads are unused.
    packageLock = sdkLock // {
      packages = lib.filterAttrs (
        path: _: !lib.hasPrefix "node_modules/@anthropic-ai/claude-agent-sdk-" path
      ) sdkLock.packages;
    };
    inherit nodejs;
    derivationArgs = {
      npmFlags = [ "--omit=optional" ];
    };
  };
in
runCommand "codex-claude-agent-runtime-${version}"
  {
    nativeBuildInputs = [
      makeWrapper
      zstd
    ];
    meta = {
      license = lib.licenses.unfree;
      mainProgram = "claude";
    };
  }
  ''
    mkdir -p "$out/bin" "$out/libexec"
    unzstd -q ${archive} -o "$out/libexec/claude"
    chmod 755 "$out/libexec/claude"
    ${
      if host.isLinux then
        ''
          makeWrapper ${stdenv.cc.bintools.dynamicLinker} "$out/bin/claude" \
            --add-flags "$out/libexec/claude" --set DISABLE_AUTOUPDATER 1
        ''
      else
        ''
          makeWrapper "$out/libexec/claude" "$out/bin/claude" --set DISABLE_AUTOUPDATER 1
        ''
    }
    ln -s ${nodejs}/bin/node "$out/bin/node"
    ln -s ${sdk}/node_modules "$out/node_modules"
    "$out/bin/claude" --version | grep -F '${version} (Claude Code)'
    (cd "$out"; "$out/bin/node" --input-type=module -e '
      import { query } from "@anthropic-ai/claude-agent-sdk";
      import { Server } from "@modelcontextprotocol/sdk/server/index.js";
      if (typeof query !== "function" || typeof Server !== "function") process.exit(1);
    ')
  ''
