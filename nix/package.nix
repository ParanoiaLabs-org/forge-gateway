{
  lib,
  rustPlatform,
  forgejo,
  forgejo-cli,
  git,
  coreutils,
  cacert,
  # Run the end-to-end suite in the check phase. It starts a throwaway
  # Forgejo on loopback inside the build sandbox.
  withE2eTests ? false,
}:

rustPlatform.buildRustPackage {
  pname = "forge-gateway";
  version = (lib.importTOML ../Cargo.toml).package.version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../src
      ../tests
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  nativeCheckInputs = lib.optionals withE2eTests [
    forgejo
    forgejo-cli
    git
    coreutils
  ];

  preCheck = lib.optionalString withE2eTests ''
    export FORGEJO_BIN=${forgejo}/bin/forgejo
    export FJ_BIN=${forgejo-cli}/bin/fj
    export HOME=$TMPDIR
    # fj builds a TLS client even for plain HTTP and wants a CA bundle.
    export SSL_CERT_FILE=${cacert}/etc/ssl/certs/ca-bundle.crt
  '';

  # Needed on macOS builders for the loopback listeners the tests open.
  __darwinAllowLocalNetworking = true;

  meta = {
    description = "Capability links, a git and API front, bundles and MCP tools for a private Forgejo";
    mainProgram = "forge-gateway";
    platforms = lib.platforms.linux;
  };
}
