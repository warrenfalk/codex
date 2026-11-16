{
  alsa-lib ? null,
  cmake,
  curl,
  formats,
  git,
  glib,
  gst_all_1,
  libopus,
  llvmPackages,
  openssl,
  python3,
  libcap ? null,
  rustPlatform,
  pkg-config,
  lib,
  stdenv,
  version ? "0.0.0",
  ...
}:
let
  mxcSdkLock = import ../nix/mxc-sdk-lock.nix {
    inherit lib formats;
    lockFile = ./Cargo.lock;
  };
  nativeAudioLibraries = [
    glib
    gst_all_1.gstreamer
    gst_all_1.gst-plugins-base
    libopus
  ] ++ lib.optionals stdenv.hostPlatform.isLinux [ alsa-lib ];
in
rustPlatform.buildRustPackage (_: {
  env = {
    PKG_CONFIG_PATH =
      lib.makeSearchPathOutput "dev" "lib/pkgconfig"
        ([ openssl ] ++ nativeAudioLibraries ++ lib.optionals stdenv.hostPlatform.isLinux [ libcap ]);

    LIBCLANG_PATH = "${llvmPackages.libclang.lib}/lib";

    # cargoBuildHook overrides HOST_CC/CXX; use the AWS-LC-specific settings
    # so its compiler probe agrees with the target compiler below.
    AWS_LC_SYS_HOST_CC = "${llvmPackages.clang}/bin/clang";
    AWS_LC_SYS_HOST_CXX = "${llvmPackages.clang}/bin/clang++";

    # rama-boring-sys honors target-specific CC/CXX vars (matches cc crate behavior).
    CC_x86_64_unknown_linux_gnu = "${llvmPackages.clang}/bin/clang";
    CXX_x86_64_unknown_linux_gnu = "${llvmPackages.clang}/bin/clang++";
  };

  pname = "codex-rs";
  inherit version;
  cargoLock.lockFile = ./Cargo.lock;
  doCheck = false;
  src = ./.;
  buildInputs = nativeAudioLibraries;

  prePatch = ''
    cp ${mxcSdkLock.lockFile} "$cargoDepsCopy/${mxcSdkLock.crateDirectory}/Cargo.lock"
  '';

  # Patch the workspace Cargo.toml so that cargo embeds the correct version in
  # CARGO_PKG_VERSION (which the binary reads via env!("CARGO_PKG_VERSION")).
  # On release commits the Cargo.toml already contains the real version and
  # this sed is a no-op.
  postPatch = ''
    sed -i 's/^version = "0\.0\.0"$/version = "${version}"/' Cargo.toml
  '';
  nativeBuildInputs = [
    cmake
    curl
    git
    llvmPackages.clang
    llvmPackages.libclang.lib
    openssl
    pkg-config
    python3
  ] ++ lib.optionals stdenv.hostPlatform.isLinux [
    libcap
  ];

  cargoLock.outputHashes = {
    "crossterm-0.29.0" = "sha256-ETTZx1d2rQqIOk6O822k2I2Hs9+uskbLB1pLke32P1k=";
    "h3-0.0.8" = "sha256-fgE0AMj5d4iattTC/yQwnACV8uEu+KR7wD29xfEm8M0=";
    "mxc-sdk-1.1.0" = "sha256-74e6KZTaErXycDIB5LxQduNvLhv1ULHlHmjmEW7sNmk=";
    "nucleo-0.5.0" = "sha256-Hm4SxtTSBrcWpXrtSqeO0TACbUxq3gizg1zD/6Yw/sI=";
    "nucleo-matcher-0.3.1" = "sha256-Hm4SxtTSBrcWpXrtSqeO0TACbUxq3gizg1zD/6Yw/sI=";
    "rmcp-3.6.0" = "sha256-yuWdAHp7ow5RkhQfnjot3Zxy17iGnkGdGYRB3T0kUgQ=";
    "runfiles-0.1.0" = "sha256-uJpVLcQh8wWZA3GPv9D8Nt43EOirajfDJ7eq/FB+tek=";
    "sqlx-core-0.9.0" = "sha256-kLvUfUy6vmL9LYU7nzHv+iB6cIJm2CjDf9Yo6wpWrWg=";
    "tokio-tungstenite-0.28.0" = "sha256-fTNFTRNKyV6gwpoYzqKfBG1VKbF5Foh3OLwj9gkf44M=";
    "tungstenite-0.27.0" = "sha256-iskbqB2ebP+4iyRE4Ve5TgGXt9z12/Dpznhmwh0wrvI=";
    "v8-152.2.0" = "sha256-/sO2tkahl8n21xhZyefKO1WIJTwarGC53flSwRl/aGE=";
  };

  meta = with lib; {
    description = "OpenAI Codex command‑line interface rust implementation";
    license = licenses.asl20;
    homepage = "https://github.com/openai/codex";
    mainProgram = "codex";
  };
})
